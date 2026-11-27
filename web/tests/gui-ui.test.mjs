import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createHash, webcrypto } from "node:crypto";
import { test as nodeTest } from "node:test";
import { fileURLToPath } from "node:url";

const appPath = fileURLToPath(new URL("../site/app.js", import.meta.url));
const highlightSource = await readFile(new URL("../site/syntax-highlight.js", import.meta.url), "utf8");
const appSource = (await readFile(appPath, "utf8")).replace('"./syntax-highlight.js"', JSON.stringify(`data:text/javascript;base64,${Buffer.from(highlightSource).toString("base64")}`));
let testId = 0;
const fakeWindows = new Set();
function clearFakeWindowTimers() {
  for (const clearTimers of fakeWindows) clearTimers();
  fakeWindows.clear();
}
const test = (name, fn) => nodeTest(name, { concurrency: false }, async (...args) => {
  try {
    return await fn(...args);
  } finally {
    clearFakeWindowTimers();
  }
});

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
  get firstChild() { return this.children[0] ?? null; }
  get textContent() { return this.children.length ? this.children.map(child => child.textContent).join("") : this._text ?? ""; }
  set textContent(value) { this.children = []; this._text = String(value); }
  append(...children) { for (const child of children) this.add(child); }
  add(child) { child.parentNode = this; this.children.push(child); }
  replaceChildren(...children) { this.children = []; this.append(...children); }
  remove() { if (this.parentNode) this.parentNode.children = this.parentNode.children.filter(child => child !== this); }
  setAttribute(name, value) { this.attributes.set(name, String(value)); }
  getAttribute(name) { return this.attributes.get(name) ?? null; }
  removeAttribute(name) { this.attributes.delete(name); }
  addEventListener(name, listener) { const handlers = this.listeners.get(name) ?? []; handlers.push(listener); this.listeners.set(name, handlers); }
  dispatch(name, extra = {}) { for (const listener of this.listeners.get(name) ?? []) listener({ type: name, preventDefault() {}, ...extra }); }
  click() { this.dispatch("click"); }
  querySelector(selector) {
    if (selector === "span:last-child") return this.label ??= new Element("span", this.ownerDocument);
    return null;
  }
  focus() { this.ownerDocument.focused = this; }
  async requestFullscreen() { this.ownerDocument.fullscreenElement = this; }
  setRangeText(value, start, end) { this.value = `${this.value.slice(0, start)}${value}${this.value.slice(end)}`; }
}

function makeDocument(confirmResult = true) {
  const timers = new Set();
  const nodes = new Map();
  const document = {
    focused: null,
    fullscreenElement: null,
    createTextNode(text) { const node = new Element("#text", document); node.textContent = text; return node; },
    createElement(tagName) { return new Element(tagName, document); },
    querySelector(selector) {
      if (selector === "#preview-host model-viewer" || selector === "#glb-preview-host model-viewer") return null;
      if (!nodes.has(selector)) nodes.set(selector, new Element(selector, document));
      return nodes.get(selector);
    },
  };
  const listeners = new Map();
  const window = {
    document,
    URL,
    crossOriginIsolated: true,
    blrIsolationReady: Promise.resolve(),
    confirm: () => confirmResult,
    addEventListener(name, listener) { const handlers = listeners.get(name) ?? []; handlers.push(listener); listeners.set(name, handlers); },
    removeEventListener(name, listener) { listeners.set(name, (listeners.get(name) ?? []).filter(item => item !== listener)); },
    setTimeout(callback, delay, ...args) {
      const timer = globalThis.setTimeout(() => {
        timers.delete(timer);
        callback(...args);
      }, delay);
      timers.add(timer);
      return timer;
    },
    clearTimeout(timer) {
      timers.delete(timer);
      globalThis.clearTimeout(timer);
    },
  };
  fakeWindows.add(() => {
    for (const timer of timers) globalThis.clearTimeout(timer);
    timers.clear();
  });
  document.defaultView = window;
  document.exitFullscreen = async () => { document.fullscreenElement = null; };
  return { document, window };
}

const scene = {
  schema: "blr-scene-v1",
  objects: [{ name: "Generated", positions: [[0, 0, 0], [1, 0, 0], [0, 1, 0]], triangles: [[0, 1, 2]], color: [1, 0, 0, 1] }],
};
const identity = { blender_version: [5, 2, 2], blender_build_hash: "d13f752e3b9c", module: "_blr_browser_probe", backend: "webgpu" };
const validBoundary = {
  wasmImports: ["wasi_snapshot_preview1.fd_write"], memoryMaxBytes: 1024,
  preopens: 0, workerTerminated: true, termination: "completed",
};

async function setup({ compile = async () => compiledResult(), guiOptions = {}, capability = { supported: true, code: "available", reason: "WebGPU is available." }, pythonResult = { ok: true, scene, identity }, waitForPrepare = true, storageEntries = [], storageFailure = false, confirmResult = true, exampleInputs, mutateExampleInputs } = {}) {
  clearFakeWindowTimers();
  const { document, window } = makeDocument(confirmResult);
  globalThis.document = document;
  globalThis.window = window;
  Object.defineProperty(globalThis, "crypto", { configurable: true, value: webcrypto });
  const storage = new Map(storageEntries);
  globalThis.__draftStorageFailure = storageFailure;
  globalThis.__draftStorage = storage;
  globalThis.localStorage = {
    getItem: key => { if (globalThis.__draftStorageFailure) throw new Error("storage unavailable"); return storage.get(key) ?? null; },
    setItem: (key, value) => { if (globalThis.__draftStorageFailure) throw new Error("storage unavailable"); storage.set(key, String(value)); },
    removeItem: key => { if (globalThis.__draftStorageFailure) throw new Error("storage unavailable"); storage.delete(key); },
  };
  globalThis.Worker = class Worker {};
  globalThis.__guiCompile = compile;
  globalThis.__lastGui = null;
  globalThis.__headlessCalls = 0;
  globalThis.__pythonCalls = 0;
  globalThis.__rustCalls = 0;
  globalThis.__guiTransportImports = 0;
  globalThis.__events = [];
  globalThis.__pythonResult = pythonResult;
  globalThis.__capability = capability;
  globalThis.__capabilityChecks = 0;
  globalThis.__userSceneObjects = 1;
  globalThis.__guiOptions = guiOptions;
  globalThis.__headlessRun = async () => { globalThis.__headlessCalls += 1; return { scene, identity }; };
  globalThis.__testPreview = {
    show: async value => {
      globalThis.__lastPreviewScene = value;
      const summary = { objects: value.objects.length, vertices: value.objects.reduce((n, object) => n + object.positions.length, 0), triangles: value.objects.reduce((n, object) => n + object.triangles.length, 0) };
      if (globalThis.__deferPreviewShow) {
        await new Promise((resolve, reject) => {
          globalThis.__finishPreviewShow = () => resolve(summary);
          globalThis.__rejectPreviewShow = reject;
        });
      }
      return summary;
    },
    clear() {}, artifact: () => globalThis.__lastPreviewScene ? new Blob(["glb"]) : undefined,
    download() {}, dispose() {}, orbit() {}, zoom() {}, pan() {}, reset() {},
  };
  const helper = new TextEncoder().encode("// fake helper");
  const helperSha256 = createHash("sha256").update(helper).digest("hex");
  const library = new Uint8Array([1, 2, 3, 4]);
  const librarySha256 = createHash("sha256").update(library).digest("hex");
  const examples = ["one", "two", "three", "four"].map((id, index) => ({ id, title: `Example ${index + 1}`, source: `pub fn scene() { /* ${id} */ }`, rustEntryPoint: "scene", pythonSource: "import bpy\\nbpy.ops.mesh.primitive_cube_add()" }));
  const manifest = { schema: "blr-rust-demo-examples-v2", helperModule: "blr_demo.rs", helperSha256, authoringLibrary: { file: "libblr.rlib", bytes: library.byteLength, sha256: librarySha256 }, compilerTarget: "wasm32-wasip1", languages: ["rust", "python"], examples };
  globalThis.__exampleInputs = exampleInputs ?? { manifest, examples: manifest.examples, helper, helperText: "// fake helper", helperSha256, library, librarySha256 };
  mutateExampleInputs?.(globalThis.__exampleInputs);
  const transformed = appSource
    .replace('import("./compiler.js")', 'Promise.resolve({ compileRust: (...args) => { globalThis.__rustCalls += 1; globalThis.__events.push("compile"); return globalThis.__guiCompile(...args); } })')
    .replace('import("./blender-runner.js")', 'Promise.resolve({ runBlenderScene: (...args) => globalThis.__headlessRun(...args), runPythonScene: async (...args) => { globalThis.__pythonCalls += 1; return globalThis.__pythonResult; } })')
    .replace('import("./scene-viewer.js")', 'Promise.resolve({ createScenePreview: () => globalThis.__testPreview })')
    .replace('import("./compiler-inputs.js")', 'Promise.resolve({ loadExampleInputs: async ({ onProgress } = {}) => { onProgress?.({ phase: "fetch", asset: "examples-manifest", state: "complete", loadedBytes: 120, totalBytes: 120, source: "network-or-cache", error: null }); return globalThis.__exampleInputs; } })')
    .replace('import("./gui-capability.js")', 'Promise.resolve({ checkBlenderCapability: async () => { globalThis.__capabilityChecks += 1; if (globalThis.__capability instanceof Error) throw globalThis.__capability; return globalThis.__capability; } })')
    .replace('import("./gui-transport.js")', 'Promise.resolve({ createBlenderGui: options => globalThis.__createGui(options) }).then(module => { globalThis.__guiTransportImports += 1; return module; })')
    .replace("void prepare();", "globalThis.__uiPrepare = prepare();")
    .replace("get ready() { return ready; },", "get ready() { return ready; }, run: runCurrentSource, startBlender, snapshotBlenderScene, clearGeneratedObjects, closeBlenderEditor, toggleBlenderFullscreen, setPreviewMode, cancel: cancelRun,");
  globalThis.__createGui = createFakeGuiFactory(guiOptions);
  await import(`data:text/javascript;base64,${Buffer.from(transformed).toString("base64")}#gui-${++testId}`);
  if (waitForPrepare) await globalThis.__uiPrepare;
  return { document, window, app: window.__blrPlayground, prepare: globalThis.__uiPrepare };
}

function compiledResult() {
  return {
    ok: true, exitCode: 0, stage: "run", compilerVersion: "test",
    stdout: 'BLR_SCENE_COMMANDS {"schema":"blr-scene-commands-v1","objects":[]}',
    guestBoundary: validBoundary,
  };
}

function createFakeGuiFactory(options) {
  return config => {
    const state = { ready: false, visibleFrame: false, lease: null, busy: false, disposed: false, disposeCount: 0, created: 0, snapshots: 0, resets: 0 };
    const fake = {
      get ready() { return state.ready; },
      get visibleFrame() { return state.visibleFrame; },
      get lease() { return state.lease; },
      get busy() { return state.busy; },
      async start() {
        globalThis.__events.push("gui-start");
        if (options.deferStart) await new Promise(resolve => { state.finishStart = resolve; });
        if (options.startFatal) {
          config.onState({ state: "fatal", fatal: true, ready: false, visibleFrame: options.visibleFatal === true, message: options.startFatal });
          throw new Error(options.startFatal);
        }
        if (options.startError) throw new Error(typeof options.startError === "function" ? options.startError() : options.startError);
        state.ready = true;
        config.onState({ state: "ready", ready: true, visibleFrame: false, leaseToken: state.lease, busy: false });
        if (options.lateStatusOnReady) {
          config.onStatus("Late startup status");
          config.onProgress?.({ phase: "initialize", asset: "gui", state: "complete", loadedBytes: null, totalBytes: null, source: "work", error: null });
        }
        if (!options.deferFrame) fake.revealFrame();
      },
      finishStart() { state.finishStart?.(); },
      emitOutput(record) { config.onOutput(record); },
      revealFrame() {
        state.visibleFrame = true;
        config.onState({ state: "frame-available", ready: true, visibleFrame: true, leaseToken: state.lease, busy: false });
      },
      invalidateDocument() {
        state.lease = null;
        config.onState({ state: "invalidated", ready: true, visibleFrame: state.visibleFrame, leaseToken: null, busy: false, lastSnapshot: state.lastSnapshot, lastSnapshotStale: Boolean(state.lastSnapshot) });
      },
      resumeDocument() {
        config.onState({ state: "ready", ready: true, visibleFrame: state.visibleFrame, leaseToken: null, busy: false, lastSnapshot: state.lastSnapshot, lastSnapshotStale: Boolean(state.lastSnapshot) });
      },
      finishCreate() {
        const pending = state.pendingCreate;
        if (!pending) throw new Error("no deferred create");
        state.pendingCreate = null;
        state.lease = `lease-${state.created}`;
        state.scene = scene;
        state.busy = false;
        state.lastSnapshot = { scene, leaseToken: state.lease, missing: 0, identity, capturedAt: 1, source: "create" };
        config.onState({ state: "ready", ready: true, leaseToken: state.lease, busy: false, requestId: pending.requestId, lastSnapshot: state.lastSnapshot, lastSnapshotStale: false });
        pending.resolve({ scene, leaseToken: state.lease, missing: 0, identity });
      },
      poison() {
        state.ready = false;
        state.lease = null;
        state.busy = false;
        config.onState({
          state: "fatal", fatal: true, ready: false, visibleFrame: state.visibleFrame,
          leaseToken: null, busy: false, message: "Blender bridge state is uncertain.",
          lastSnapshot: { scene: state.scene ?? scene, leaseToken: "lease-1", missing: 0, identity, capturedAt: 1, source: "create" },
          lastSnapshotStale: true,
        });
      },
      emitFatal(message = "Late fatal startup callback.") {
        config.onState({ state: "fatal", fatal: true, ready: false, visibleFrame: state.visibleFrame, message });
      },
      async createScene(commandsJson, { signal } = {}) {
        if (signal?.aborted) throw new DOMException("canceled", "AbortError");
        if (options.createError && options.createErrorAt !== "after-dispatch") {
          if (options.createErrorAt === "before-dispatch") config.onState({ state: "fatal", fatal: true, ready: false, message: options.createError });
          throw new Error(options.createError);
        }
        if (typeof commandsJson !== "string" || JSON.parse(commandsJson).schema !== "blr-scene-commands-v1") {
          throw new Error("GUI transport requires bounded raw scene-command JSON.");
        }
        state.commandsJson = commandsJson;
        state.busy = true;
        state.created += 1;
        const requestId = state.created;
        config.onState({ state: "busy", ready: true, leaseToken: state.lease, busy: true, requestId });
        if (options.createError && options.createErrorAt === "after-dispatch") {
          config.onState({ state: "fatal", fatal: true, ready: false, message: options.createError });
          throw new Error(options.createError);
        }
        if (options.deferCreate && state.created === 1) {
          return new Promise((resolve, reject) => {
            state.pendingCreate = { resolve, requestId };
            signal?.addEventListener("abort", () => reject(new DOMException("canceled", "AbortError")), { once: true });
          });
        }
        state.lease = `lease-${state.created}`;
        state.scene = scene;
        state.busy = false;
        state.lastSnapshot = { scene, leaseToken: state.lease, missing: 0, identity, capturedAt: 1, source: "create" };
        config.onState({ state: "ready", ready: true, leaseToken: state.lease, busy: false, requestId, lastSnapshot: state.lastSnapshot, lastSnapshotStale: false });
        return { scene: state.scene, leaseToken: state.lease, missing: 0, identity };
      },
      async runPython(source, { signal } = {}) {
        if (signal?.aborted) throw new DOMException("canceled", "AbortError");
        if (options.pythonError) throw new Error(options.pythonError);
        state.pythonSource = source;
        globalThis.__pythonCalls += 1;
        if (globalThis.__pythonResult?.ok === false) return { ...globalThis.__pythonResult, leaseToken: state.lease };
        if (options.deferPython) {
          state.busy = true;
          return new Promise((resolve, reject) => {
            state.pendingPython = { resolve, reject };
            signal?.addEventListener("abort", () => reject(new DOMException("closed", "AbortError")), { once: true });
          });
        }
        state.created += 1;
        state.lease = `lease-${state.created}`;
        state.scene = globalThis.__pythonResult.scene ?? scene;
        state.busy = false;
        state.lastSnapshot = { scene: state.scene, leaseToken: state.lease, missing: 0, identity, capturedAt: 1, source: "create" };
        return { ...globalThis.__pythonResult, leaseToken: state.lease };
      },
      async snapshot() {
        if (!state.lease) throw new Error("no active lease");
        state.snapshots += 1;
        const value = { scene: state.scene, leaseToken: state.lease, missing: 0, identity };
        state.lastSnapshot = { ...value, capturedAt: 1, source: "snapshot" };
        config.onState({ state: "ready", ready: true, leaseToken: state.lease, busy: false, lastSnapshot: state.lastSnapshot, lastSnapshotStale: false });
        if (state.deferSnapshot) {
          return new Promise((resolve, reject) => { state.pendingSnapshot = { resolve, reject }; });
        }
        return value;
      },
      async reset() {
        const oldLease = state.lease;
        if (!oldLease) throw new Error("no active lease");
        state.resets += 1;
        state.lease = null;
        config.onState({ state: "ready", ready: true, leaseToken: null, busy: false });
        if (state.deferReset) {
          return new Promise((resolve, reject) => { state.pendingReset = { resolve, reject }; });
        }
        return { reset: true, leaseToken: oldLease, removed: 1, missing: 0, relinquished: state.resetRelinquished ?? 0, identity };
      },
      dispose() {
        state.disposeCount += 1;
        state.disposed = true;
        state.ready = false;
        config.onState({ state: "disposed", ready: false, leaseToken: null, busy: false });
      },
      state,
    };
    globalThis.__lastGui = fake;
    return fake;
  };
}

test("Start Blender opens the editable workspace without compiling Rust", async () => {
  const { document, app } = await setup();
  assert.equal(document.querySelector("#example-select").children.length, 4);
  assert.equal(document.querySelector("#language-select").value, "rust");
  await app.startBlender();
  const gui = globalThis.__lastGui;
  assert.equal(gui.state.ready, true);
  assert.equal(gui.state.created, 0);
  assert.equal(document.querySelector("#blender-gui-host").hidden, false);
  assert.equal(document.querySelector("#glb-preview-host").hidden, true);
});

test("legacy raw Rust drafts migrate as full programs and reset restores the manifest scene", async () => {
  const legacyKey = "blr-playground-draft-v1:one";
  const versionedKey = "blr-playground-rust-draft-v2:one";
  const legacySource = "fn main() { println!(\"saved\"); }";
  const { document } = await setup({ storageEntries: [[legacyKey, legacySource]] });
  const editor = document.querySelector("#source-editor");
  const entrypoint = document.querySelector("#entrypoint-select");
  assert.equal(editor.value, legacySource);
  assert.equal(entrypoint.value, "main");
  assert.deepEqual(JSON.parse(globalThis.__draftStorage.get(versionedKey)), {
    schema: "blr-rust-draft-v2", source: legacySource, entryPoint: "main",
  });
  assert.equal(globalThis.__draftStorage.get(legacyKey), legacySource, "migration keeps the original draft intact");

  entrypoint.value = "scene";
  entrypoint.dispatch("change");
  document.querySelector("#reset-button").click();
  assert.equal(editor.value, "pub fn scene() { /* one */ }");
  assert.equal(entrypoint.value, "scene");
  assert.equal(globalThis.__draftStorage.has(versionedKey), false);
  assert.equal(globalThis.__draftStorage.has(legacyKey), false, "explicit reset clears only the selected example's legacy draft");
});

test("Rust source and entrypoint survive language and example changes", async () => {
  const { document, app } = await setup();
  await app.startBlender();
  app.setPreviewMode("glb");
  const editor = document.querySelector("#source-editor");
  const language = document.querySelector("#language-select");
  const example = document.querySelector("#example-select");
  const entrypoint = document.querySelector("#entrypoint-select");
  const draftStatus = document.querySelector("#draft-status");

  editor.value = "fn main() { println!(\"one\"); }";
  editor.dispatch("input");
  entrypoint.value = "main";
  entrypoint.dispatch("change");
  draftStatus.textContent = "Stale error";
  language.value = "python";
  language.dispatch("change");
  assert.equal(language.value, "python");
  assert.equal(draftStatus.textContent, "");
  assert.deepEqual(JSON.parse(globalThis.__draftStorage.get("blr-playground-rust-draft-v2:one")), {
    schema: "blr-rust-draft-v2", source: "fn main() { println!(\"one\"); }", entryPoint: "main",
  });
  await new Promise(resolve => setTimeout(resolve, 300));
  assert.equal(draftStatus.textContent, "", "the canceled autosave timer must not restore a stale summary");
  assert.equal(document.querySelector("#entrypoint-control").hidden, true);
  language.value = "rust";
  language.dispatch("change");
  assert.equal(language.value, "rust");
  assert.equal(draftStatus.textContent, "");
  assert.equal(editor.value, "fn main() { println!(\"one\"); }");
  assert.equal(entrypoint.value, "main");

  draftStatus.textContent = "Stale error";
  example.value = "two";
  example.dispatch("change");
  assert.equal(example.value, "two");
  assert.equal(draftStatus.textContent, "");
  assert.equal(editor.value, "pub fn scene() { /* two */ }");
  assert.equal(entrypoint.value, "scene");
  example.value = "one";
  example.dispatch("change");
  assert.equal(editor.value, "fn main() { println!(\"one\"); }");
  assert.equal(entrypoint.value, "main");
});

test("autosave timers from a replaced UI fixture cannot write into the next fixture storage", async () => {
  const first = await setup();
  const editor = first.document.querySelector("#source-editor");
  editor.value = "fn main() { /* old fixture */ }";
  editor.dispatch("input");

  await setup();
  const replacementStorage = globalThis.__draftStorage;
  await new Promise(resolve => setTimeout(resolve, 300));
  assert.equal(replacementStorage.has("blr-playground-rust-draft-v2:one"), false);
});

test("portable draft load validates before mutation and replaces only its target draft", async () => {
  const { document } = await setup();
  const editor = document.querySelector("#source-editor");
  const original = editor.value;
  const fileInput = document.querySelector("#draft-file-input");
  const load = async record => {
    fileInput.files = [new Blob([JSON.stringify(record)])];
    fileInput.dispatch("change");
    await new Promise(resolve => setImmediate(resolve));
  };
  await load({ schema: "blr-playground-draft-v1", exampleId: "missing", language: "rust", source: "fn main() {}", entryPoint: "main" });
  assert.equal(editor.value, original);
  assert.match(document.querySelector("#draft-status").textContent, /unknown example/i);

  await load({ schema: "blr-playground-draft-v1", exampleId: "two", language: "rust", source: "fn main() { println!(\"loaded\"); }", entryPoint: "main" });
  assert.equal(document.querySelector("#example-select").value, "two");
  assert.equal(editor.value, "fn main() { println!(\"loaded\"); }");
  assert.deepEqual(JSON.parse(globalThis.__draftStorage.get("blr-playground-rust-draft-v2:two")), {
    schema: "blr-rust-draft-v2", source: "fn main() { println!(\"loaded\"); }", entryPoint: "main",
  });

  await load({ schema: "blr-playground-draft-v1", exampleId: "one", language: "rust", source: "fn main() { println!(\"active\"); }", entryPoint: "main" });
  assert.equal(editor.value, "fn main() { println!(\"active\"); }");
  assert.equal(document.querySelector("#entrypoint-select").value, "main");
});

test("asynchronous portable draft loads preserve current edits and selections", async () => {
  const targetKey = "blr-playground-rust-draft-v2:two";
  const storedTarget = JSON.stringify({ schema: "blr-rust-draft-v2", source: "pub fn scene() { /* stored target */ }", entryPoint: "main" });
  const incoming = JSON.stringify({ schema: "blr-playground-draft-v1", exampleId: "two", language: "rust", source: "pub fn scene() { /* imported target */ }", entryPoint: "scene" });
  const cases = [
    {
      name: "editor edit",
      mutate(document) {
        const editor = document.querySelector("#source-editor");
        editor.value = "pub fn scene() { /* current edit */ }";
        editor.dispatch("input");
      },
      expected: { example: "one", language: "rust", source: "pub fn scene() { /* current edit */ }", entryPoint: "scene" },
    },
    {
      name: "example selection",
      mutate(document) {
        const select = document.querySelector("#example-select");
        select.value = "two";
        select.dispatch("change");
      },
      expected: { example: "two", language: "rust", source: "pub fn scene() { /* stored target */ }", entryPoint: "main" },
    },
    {
      name: "entrypoint selection",
      mutate(document) {
        const select = document.querySelector("#entrypoint-select");
        select.value = "main";
        select.dispatch("change");
      },
      expected: { example: "one", language: "rust", source: "pub fn scene() { /* one */ }", entryPoint: "main" },
    },
  ];

  for (const scenario of cases) {
    const { document } = await setup({ storageEntries: [[targetKey, storedTarget]] });
    const exampleSelect = document.querySelector("#example-select");
    exampleSelect.value = "one";
    exampleSelect.dispatch("change");
    const input = document.querySelector("#draft-file-input");
    let finishRead;
    const read = new Promise(resolve => { finishRead = resolve; });
    input.files = [{ size: new TextEncoder().encode(incoming).byteLength, arrayBuffer: () => read }];
    input.dispatch("change");
    assert.equal(document.querySelector("#load-draft").disabled, true, `${scenario.name}: load is disabled while reading`);

    scenario.mutate(document);
    const storageAfterMutation = [...globalThis.__draftStorage];
    finishRead(new TextEncoder().encode(incoming).buffer);
    await new Promise(resolve => setImmediate(resolve));

    assert.equal(document.querySelector("#example-select").value, scenario.expected.example, `${scenario.name}: selected example survives`);
    assert.equal(document.querySelector("#language-select").value, scenario.expected.language, `${scenario.name}: selected language survives`);
    assert.equal(document.querySelector("#source-editor").value, scenario.expected.source, `${scenario.name}: current editor survives`);
    assert.equal(document.querySelector("#entrypoint-select").value, scenario.expected.entryPoint, `${scenario.name}: Rust entrypoint survives`);
    assert.deepEqual([...globalThis.__draftStorage], storageAfterMutation, `${scenario.name}: load does not change saved drafts`);
    assert.equal(globalThis.__draftStorage.get(targetKey), storedTarget, `${scenario.name}: imported target stays untouched`);
    assert.match(document.querySelector("#draft-status").textContent, /not loaded: Draft was not loaded because the editor changed/i);
    assert.equal(document.querySelector("#load-draft").disabled, false, `${scenario.name}: load control recovers`);
    assert.equal(input.value, "", `${scenario.name}: file input resets`);
  }
});

test("Shift+Tab from the editor returns to the previous enabled visible control", async () => {
  const { document } = await setup();
  const editor = document.querySelector("#source-editor");
  editor.dispatch("keydown", { key: "Tab", shiftKey: true, ctrlKey: false, metaKey: false, altKey: false });
  assert.equal(document.focused, document.querySelector("#entrypoint-select"));
});

test("Shift+Tab skips the hidden Rust entrypoint control for Python", async () => {
  const { document } = await setup();
  const language = document.querySelector("#language-select");
  language.value = "python";
  language.dispatch("change");
  document.querySelector("#source-editor").dispatch("keydown", { key: "Tab", shiftKey: true, ctrlKey: false, metaKey: false, altKey: false });
  assert.equal(document.focused, language);
});

test("portable draft load accepts the full UTF-8 source limit after JSON escaping", async () => {
  const { document } = await setup();
  const source = "\0".repeat(256 * 1024);
  document.querySelector("#source-editor").value = source;
  let file;
  const originalCreateObjectURL = URL.createObjectURL;
  URL.createObjectURL = blob => { file = blob; return "blob:portable-draft-test"; };
  try {
    document.querySelector("#download-draft").click();
  } finally {
    URL.createObjectURL = originalCreateObjectURL;
  }
  assert.ok(file.size <= 6 * 256 * 1024 + 2048);
  assert.deepEqual(JSON.parse(await file.text()), {
    schema: "blr-playground-draft-v1", exampleId: "one", language: "rust", source, entryPoint: "scene",
  });
  const input = document.querySelector("#draft-file-input");
  input.files = [file];
  input.dispatch("change");
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(document.querySelector("#source-editor").value, source);
});

test("offscreen legacy drafts require confirmation and malformed target storage remains intact", async () => {
  const legacyKey = "blr-playground-draft-v1:two";
  const corruptKey = "blr-playground-rust-draft-v2:three";
  const corrupt = "{broken";
  const { document } = await setup({ storageEntries: [[legacyKey, "fn main() { /* old */ }"], [corruptKey, corrupt]], confirmResult: false });
  const initialSource = document.querySelector("#source-editor").value;
  const input = document.querySelector("#draft-file-input");
  input.files = [new Blob([JSON.stringify({ schema: "blr-playground-draft-v1", exampleId: "two", language: "rust", source: "fn main() { /* incoming */ }", entryPoint: "main" })])];
  input.dispatch("change");
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(document.querySelector("#source-editor").value, initialSource, "canceled load does not replace the visible editor");
  assert.equal(globalThis.__draftStorage.get(legacyKey), "fn main() { /* old */ }");

  input.files = [new Blob([JSON.stringify({ schema: "blr-playground-draft-v1", exampleId: "three", language: "rust", source: "pub fn scene() {}", entryPoint: "scene" })])];
  input.dispatch("change");
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(globalThis.__draftStorage.get(corruptKey), corrupt);
  assert.equal(document.querySelector("#source-editor").value, "pub fn scene() {}");
  assert.match(document.querySelector("#draft-status").textContent, /malformed saved Rust draft.*unchanged/i);
});

test("an entrypoint-only overwrite of an edited Rust target requires confirmation", async () => {
  const key = "blr-playground-rust-draft-v2:two";
  const source = "pub fn scene() { /* two */ }";
  const saved = JSON.stringify({ schema: "blr-rust-draft-v2", source, entryPoint: "main" });
  const { document } = await setup({ storageEntries: [[key, saved]], confirmResult: false });
  const initialSource = document.querySelector("#source-editor").value;
  const input = document.querySelector("#draft-file-input");
  input.files = [new Blob([JSON.stringify({ schema: "blr-playground-draft-v1", exampleId: "two", language: "rust", source, entryPoint: "scene" })])];
  input.dispatch("change");
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(globalThis.__draftStorage.get(key), saved);
  assert.equal(document.querySelector("#source-editor").value, initialSource);
  assert.match(document.querySelector("#draft-status").textContent, /^Draft load canceled[.!]?$/i);
});

test("portable load reports a tab-only draft when browser storage cannot save it", async () => {
  const { document } = await setup({ storageFailure: true });
  const input = document.querySelector("#draft-file-input");
  input.files = [new Blob([JSON.stringify({ schema: "blr-playground-draft-v1", exampleId: "two", language: "python", source: "print('portable')" })])];
  input.dispatch("change");
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(document.querySelector("#source-editor").value, "print('portable')");
  assert.match(document.querySelector("#draft-status").textContent, /loaded in this tab.*browser storage is unavailable/i);
});

test("loading Python leaves the target's legacy Rust storage untouched", async () => {
  const legacyKey = "blr-playground-draft-v1:two";
  const legacy = "fn main() { /* legacy stays */ }";
  const { document } = await setup({ storageEntries: [[legacyKey, legacy]] });
  const input = document.querySelector("#draft-file-input");
  input.files = [new Blob([JSON.stringify({ schema: "blr-playground-draft-v1", exampleId: "two", language: "python", source: "print('python')" })])];
  input.dispatch("change");
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(globalThis.__draftStorage.get(legacyKey), legacy);
  assert.equal(globalThis.__draftStorage.has("blr-playground-rust-draft-v2:two"), false);
  assert.equal(document.querySelector("#source-editor").value, "print('python')");
});

test("draft download availability follows language changes and reset source", async () => {
  const key = "blr-playground-rust-draft-v2:one";
  const oversized = "x".repeat(256 * 1024 + 1);
  const stored = JSON.stringify({ schema: "blr-rust-draft-v2", source: oversized, entryPoint: "scene" });
  const { document } = await setup({ storageEntries: [[key, stored]] });
  const editor = document.querySelector("#source-editor");
  const download = document.querySelector("#download-draft");
  assert.equal(download.disabled, true);
  const language = document.querySelector("#language-select");
  language.value = "python";
  language.dispatch("change");
  assert.equal(download.disabled, false);
  language.value = "rust";
  language.dispatch("change");
  assert.equal(editor.value, oversized);
  assert.equal(download.disabled, true);
  document.querySelector("#reset-button").click();
  assert.equal(download.disabled, false);
});

test("canceling an overwrite leaves editor and saved target draft unchanged", async () => {
  const key = "blr-playground-rust-draft-v2:one";
  const prior = JSON.stringify({ schema: "blr-rust-draft-v2", source: "fn main() { /* saved */ }", entryPoint: "main" });
  const { document } = await setup({ storageEntries: [[key, prior]], confirmResult: false });
  const editor = document.querySelector("#source-editor");
  const input = document.querySelector("#draft-file-input");
  input.files = [new Blob([JSON.stringify({ schema: "blr-playground-draft-v1", exampleId: "one", language: "rust", source: "fn main() { /* incoming */ }", entryPoint: "main" })])];
  input.dispatch("change");
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(editor.value, "fn main() { /* saved */ }");
  assert.equal(globalThis.__draftStorage.get(key), prior);
  assert.match(document.querySelector("#draft-status").textContent, /^Draft load canceled[.!]?$/i);
});

test("full-program selection reaches the compiler in both preview modes", async () => {
  const optionsSeen = [];
  const { document, app } = await setup({ compile: async (source, options) => {
    optionsSeen.push(options.entryPoint);
    return compiledResult();
  } });
  const entrypoint = document.querySelector("#entrypoint-select");
  entrypoint.value = "main";
  entrypoint.dispatch("change");
  await app.run();
  app.setPreviewMode("glb");
  await app.run();
  assert.deepEqual(optionsSeen, ["main", "main"]);
  assert.equal(globalThis.__headlessCalls, 1);
  assert.equal(globalThis.__lastGui.state.created, 1);
});

test("entrypoint control is disabled for the active Rust run", async () => {
  let finishCompile;
  const { document, app } = await setup({ compile: () => new Promise(resolve => { finishCompile = resolve; }) });
  const entrypoint = document.querySelector("#entrypoint-select");
  const pending = app.run();
  for (let index = 0; index < 20 && !finishCompile; index += 1) await new Promise(resolve => setImmediate(resolve));
  assert.equal(typeof finishCompile, "function");
  assert.equal(entrypoint.disabled, true);
  assert.equal(document.querySelector("#load-draft").disabled, true);
  finishCompile(compiledResult());
  await pending;
  assert.equal(entrypoint.disabled, false);
  assert.equal(document.querySelector("#load-draft").disabled, false);
});

test("malformed versioned drafts preserve stored data and use the legacy fallback", async () => {
  const versionedKey = "blr-playground-rust-draft-v2:one";
  const legacyKey = "blr-playground-draft-v1:one";
  const malformed = JSON.stringify({ schema: "blr-rust-draft-v2", source: "corrupt", entryPoint: "guess", extra: true });
  const { document } = await setup({ storageEntries: [[versionedKey, malformed], [legacyKey, "fn main() { /* legacy */ }"]] });
  assert.equal(document.querySelector("#source-editor").value, "fn main() { /* legacy */ }");
  assert.equal(document.querySelector("#entrypoint-select").value, "main");
  assert.equal(globalThis.__draftStorage.get(versionedKey), malformed);
  assert.equal(globalThis.__draftStorage.get(legacyKey), "fn main() { /* legacy */ }");
});

test("examples setup rejects an authoring library with inconsistent digest fields or bytes", async () => {
  const wrongField = await setup({ mutateExampleInputs: inputs => { inputs.librarySha256 = "0".repeat(64); } });
  assert.equal(wrongField.app.ready, false);
  assert.match(wrongField.document.querySelector("#diagnostics").textContent, /examples manifest is invalid/i);

  const wrongBytes = await setup({ mutateExampleInputs: inputs => { inputs.library[0] ^= 1; } });
  assert.equal(wrongBytes.app.ready, false);
  assert.match(wrongBytes.document.querySelector("#diagnostics").textContent, /authoring library did not match/i);
});

test("storage failures keep the Rust source and entrypoint in the current tab", async () => {
  const { document } = await setup({ storageFailure: true });
  const editor = document.querySelector("#source-editor");
  const entrypoint = document.querySelector("#entrypoint-select");
  const language = document.querySelector("#language-select");
  editor.value = "fn main() { /* tab draft */ }";
  editor.dispatch("input");
  entrypoint.value = "main";
  entrypoint.dispatch("change");
  language.value = "python";
  language.dispatch("change");
  language.value = "rust";
  language.dispatch("change");
  assert.equal(editor.value, "fn main() { /* tab draft */ }");
  assert.equal(entrypoint.value, "main");
});

test("an explicit Rust run starts Blender alongside compilation and waits before scene submission", async () => {
  let finishCompile;
  const { app } = await setup({
    guiOptions: { deferStart: true },
    compile: () => new Promise(resolve => { finishCompile = resolve; }),
  });
  const running = app.run();
  for (let index = 0; index < 20 && !finishCompile; index += 1) await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(globalThis.__events.slice(0, 2), ["gui-start", "compile"]);
  assert.equal(globalThis.__lastGui.state.created, 0);
  globalThis.__lastGui.finishStart();
  finishCompile(compiledResult());
  await running;
  assert.equal(globalThis.__lastGui.state.created, 1);
  assert.equal(globalThis.__headlessCalls, 0);
});

test("startup rejection is consumed during compilation and falls back only after valid Rust output", async () => {
  let finishCompile;
  const { app } = await setup({
    guiOptions: { startError: "temporary editor startup failure" },
    compile: () => new Promise(resolve => { finishCompile = resolve; }),
  });
  const running = app.run();
  for (let index = 0; index < 20 && !finishCompile; index += 1) await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(globalThis.__events.slice(0, 2), ["gui-start", "compile"]);
  for (let index = 0; index < 20 && !globalThis.__lastGui?.state.disposed; index += 1) await new Promise(resolve => setImmediate(resolve));
  assert.equal(globalThis.__lastGui.state.disposed, true);
  assert.equal(globalThis.__headlessCalls, 0, "the failed editor does not run incomplete compiler output");
  finishCompile(compiledResult());
  await running;
  assert.equal(globalThis.__headlessCalls, 1);
});

test("Rust compile failure after startup rejection preserves the prior GLB without fallback execution", async () => {
  const { app } = await setup();
  app.setPreviewMode("glb", true);
  await app.run();
  const priorPreview = globalThis.__lastPreviewScene;
  const headlessCalls = globalThis.__headlessCalls;
  app.setPreviewMode("blender");
  globalThis.__guiOptions.startError = "editor failed during compile";
  let finishCompile;
  globalThis.__guiCompile = () => new Promise(resolve => { finishCompile = resolve; });
  const running = app.run();
  for (let index = 0; index < 20 && !finishCompile; index += 1) await new Promise(resolve => setImmediate(resolve));
  for (let index = 0; index < 20 && !globalThis.__lastGui?.state.disposed; index += 1) await new Promise(resolve => setImmediate(resolve));
  finishCompile({ ok: false, exitCode: 1, stage: "compile", stderr: "invalid source" });
  await running;
  assert.equal(globalThis.__headlessCalls, headlessCalls);
  app.setPreviewMode("glb");
  assert.equal(globalThis.__lastPreviewScene, priorPreview);
});

test("late successful startup cannot overwrite a Rust compile failure or its cleared progress", async () => {
  let finishCompile;
  const { document, app } = await setup({
    guiOptions: { deferStart: true, lateStatusOnReady: true },
    compile: () => new Promise(resolve => { finishCompile = resolve; }),
  });
  const running = app.run();
  for (let index = 0; index < 20 && !finishCompile; index += 1) await new Promise(resolve => setImmediate(resolve));
  finishCompile({ ok: false, exitCode: 1, stage: "compile", stderr: "bad Rust source" });
  await running;
  const failureNote = document.querySelector("#runtime-note").textContent;
  globalThis.__lastGui.finishStart();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(globalThis.__lastGui.state.ready, true);
  assert.equal(globalThis.__lastGui.state.disposed, false);
  assert.equal(document.querySelector("#runtime-note").textContent, failureNote);
  assert.equal(document.querySelector("#loading-progress").hidden, true);
  assert.equal(globalThis.__headlessCalls, 0);
});

test("cancel during overlapped startup keeps terminal status and leaves a ready editor available", async () => {
  let finishCompile;
  const { document, app } = await setup({
    guiOptions: { deferStart: true, lateStatusOnReady: true },
    compile: () => new Promise(resolve => { finishCompile = resolve; }),
  });
  const running = app.run();
  for (let index = 0; index < 20 && !finishCompile; index += 1) await new Promise(resolve => setImmediate(resolve));
  app.cancel();
  const canceledNote = document.querySelector("#runtime-note").textContent;
  globalThis.__lastGui.finishStart();
  finishCompile(compiledResult());
  await running;
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(globalThis.__lastGui.state.ready, true, "a startup that becomes ready is retained for editing");
  assert.equal(globalThis.__lastGui.state.disposed, false);
  assert.equal(document.querySelector("#runtime-note").textContent, canceledNote);
  assert.equal(document.querySelector("#loading-progress").hidden, true);
  assert.equal(globalThis.__headlessCalls, 0);
});

test("an explicit GLB Rust run never starts the Blender editor", async () => {
  const { document, app } = await setup();
  app.setPreviewMode("glb", true);
  assert.equal(document.querySelector("#viewport-empty").hidden, false);
  await app.run();
  assert.equal(globalThis.__headlessCalls, 1);
  assert.equal(globalThis.__lastGui, null);
  assert.equal(globalThis.__events.includes("gui-start"), false);
});

test("runtime readiness waits for the visible frame without creating scene objects", async () => {
  const { document, app } = await setup({ guiOptions: { deferFrame: true } });
  const starting = app.startBlender();
  for (let index = 0; index < 20 && !globalThis.__lastGui?.state.ready; index += 1) await new Promise(resolve => setImmediate(resolve));
  assert.equal(globalThis.__lastGui.state.ready, true);
  assert.equal(globalThis.__lastGui.state.visibleFrame, false);
  assert.equal(globalThis.__lastGui.state.created, 0);
  assert.match(document.querySelector("#mode-help").textContent, /Start Blender.*run an example/i);
  assert.doesNotMatch(document.querySelector("#mode-help").textContent, /Rust or Python.*generated scene/i);
  globalThis.__lastGui.revealFrame();
  await starting;
  assert.match(document.querySelector("#mode-help").textContent, /Run Rust or Python to .*generated objects.*snapshot.*only.*objects/i);
  assert.deepEqual([document.querySelector("#mode-blender").getAttribute("aria-pressed"), document.querySelector("#mode-glb").getAttribute("aria-pressed")], ["true", "false"]);
  assert.equal(globalThis.__lastGui.state.created, 0);
});

test("a ready-before-frame callback cannot re-enable Start or create a second frame waiter", async () => {
  const { document, app } = await setup({ guiOptions: { deferFrame: true } });
  const starting = app.startBlender();
  for (let index = 0; index < 20 && !globalThis.__lastGui?.state.ready; index += 1) await new Promise(resolve => setImmediate(resolve));
  assert.equal(globalThis.__lastGui.state.ready, true);
  assert.equal(globalThis.__lastGui.state.visibleFrame, false);
  assert.equal(document.querySelector("#start-blender").disabled, true);
  await app.startBlender();
  assert.equal(globalThis.__events.filter(event => event === "gui-start").length, 1);
  globalThis.__lastGui.revealFrame();
  await starting;
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(globalThis.__lastGui.state.ready, true);
  assert.equal(globalThis.__lastGui.state.disposed, false, "an older startup waiter cannot time out and dispose the ready editor");
  assert.equal(document.querySelector("#start-blender").disabled, true);
});

test("fullscreen opens the visible Blender canvas and can return to the page layout", async () => {
  const { document, app } = await setup();
  await app.startBlender();
  app.setPreviewMode("glb");
  await app.toggleBlenderFullscreen();
  assert.equal(document.fullscreenElement, document.querySelector("#blender-gui-host"));
  assert.equal(document.querySelector("#blender-gui-host").hidden, false);
  await app.toggleBlenderFullscreen();
  assert.equal(document.fullscreenElement, null);
});

test("GUI runs replace the prior generated lease and preserve separate user Blender contents", async () => {
  const { document, app } = await setup();
  await app.startBlender();
  const gui = globalThis.__lastGui;
  await app.run();
  assert.equal(gui.state.created, 1);
  assert.equal(typeof gui.state.commandsJson, "string");
  assert.equal(globalThis.__headlessCalls, 0);
  assert.match(document.querySelector("#preview-badge").textContent, /Blender scene ready/i);
  await app.run();
  assert.equal(gui.state.created, 2, "a successful rerun replaces the active generated lease");
  assert.equal(gui.state.lease, "lease-2");
  assert.equal(globalThis.__userSceneObjects, 1, "objects outside the generated lease remain");
  gui.state.resetRelinquished = 2;
  await app.clearGeneratedObjects();
  assert.equal(gui.state.resets, 1);
  assert.equal(gui.state.lease, null);
  assert.match(document.querySelector("#runtime-note").textContent, /Kept 2 generated datablocks still used by other Blender data\. Your Blender objects remain/);
  await app.run();
  assert.equal(gui.state.created, 3);
});

test("GLB mode hides the live workspace, snapshot is explicit, and returning to editing marks it stale", async () => {
  const { document, app } = await setup();
  await app.startBlender();
  const gui = globalThis.__lastGui;
  await app.run();
  app.setPreviewMode("glb");
  assert.equal(document.querySelector("#blender-gui-host").hidden, true);
  assert.deepEqual([document.querySelector("#mode-glb").getAttribute("aria-pressed"), document.querySelector("#mode-blender").getAttribute("aria-pressed")], ["true", "false"]);
  assert.equal(gui.state.disposed, false);
  assert.match(document.querySelector("#mode-help").textContent, /(?=.*GLB preview)(?=.*Blender.*snapshot.*generated objects)/is);
  assert.match(document.querySelector("#viewport-message").textContent, /snapshot/i);
  await app.snapshotBlenderScene();
  assert.equal(gui.state.snapshots, 1);
  assert.match(document.querySelector("#preview-badge").textContent, /GLB snapshot · current/);
  assert.match(document.querySelector("#mode-help").textContent, /Snapshot includes generated objects only/i);
  app.setPreviewMode("blender");
  assert.equal(document.querySelector("#blender-gui-host").hidden, false);
  app.setPreviewMode("glb");
  assert.match(document.querySelector("#preview-badge").textContent, /GLB snapshot · out of date/);
  assert.match(document.querySelector("#mode-help").textContent, /(?=.*snapshot is out of date)(?=.*Update it.*Blender)/is);
  assert.equal(gui.state.disposed, false);
});

test("a deferred GLB snapshot cannot overwrite document invalidation status", async () => {
  const { document, app } = await setup();
  await app.startBlender();
  const gui = globalThis.__lastGui;
  await app.run();
  app.setPreviewMode("glb");
  await app.snapshotBlenderScene();
  assert.match(document.querySelector("#preview-badge").textContent, /GLB snapshot · current/);

  app.setPreviewMode("blender");
  globalThis.__deferPreviewShow = true;
  const pending = app.snapshotBlenderScene();
  for (let index = 0; index < 20 && !globalThis.__finishPreviewShow; index += 1) await new Promise(resolve => setImmediate(resolve));
  assert.equal(typeof globalThis.__finishPreviewShow, "function");

  gui.invalidateDocument();
  const invalidatedNote = document.querySelector("#runtime-note").textContent;
  globalThis.__finishPreviewShow();
  globalThis.__deferPreviewShow = false;
  await pending;

  assert.match(document.querySelector("#preview-badge").textContent, /previous document/i);
  assert.match(document.querySelector("#mode-help").textContent, /previous .*document/i);
  assert.equal(document.querySelector("#runtime-note").textContent, invalidatedNote);
  assert.doesNotMatch(document.querySelector("#preview-badge").textContent, /snapshot · current/);
  assert.equal(gui.state.disposed, false);
});

test("a rejected deferred snapshot preserves document invalidation status", async () => {
  const { document, app } = await setup();
  await app.startBlender();
  const gui = globalThis.__lastGui;
  await app.run();
  app.setPreviewMode("glb");
  await app.snapshotBlenderScene();
  app.setPreviewMode("blender");

  gui.state.deferSnapshot = true;
  const pending = app.snapshotBlenderScene();
  for (let index = 0; index < 20 && !gui.state.pendingSnapshot; index += 1) await new Promise(resolve => setImmediate(resolve));
  assert.equal(typeof gui.state.pendingSnapshot?.reject, "function");

  gui.invalidateDocument();
  const invalidatedNote = document.querySelector("#runtime-note").textContent;
  gui.state.pendingSnapshot.reject(new Error("late snapshot failure"));
  await pending;

  assert.equal(document.querySelector("#runtime-note").textContent, invalidatedNote);
  assert.match(document.querySelector("#runtime-note").textContent, /document changed/i);
  assert.match(document.querySelector("#preview-badge").textContent, /previous document/i);
});

test("a rejected deferred preview preserves document invalidation status", async () => {
  const { document, app } = await setup();
  await app.startBlender();
  const gui = globalThis.__lastGui;
  await app.run();
  app.setPreviewMode("glb");
  await app.snapshotBlenderScene();
  app.setPreviewMode("blender");

  globalThis.__deferPreviewShow = true;
  const pending = app.snapshotBlenderScene();
  for (let index = 0; index < 20 && !globalThis.__rejectPreviewShow; index += 1) await new Promise(resolve => setImmediate(resolve));
  assert.equal(typeof globalThis.__rejectPreviewShow, "function");

  gui.invalidateDocument();
  const invalidatedNote = document.querySelector("#runtime-note").textContent;
  globalThis.__rejectPreviewShow(new Error("late preview failure"));
  globalThis.__deferPreviewShow = false;
  await pending;

  assert.equal(document.querySelector("#runtime-note").textContent, invalidatedNote);
  assert.match(document.querySelector("#runtime-note").textContent, /document changed/i);
  assert.match(document.querySelector("#preview-badge").textContent, /previous document/i);
});

test("a rejected reset from a replaced GUI cannot overwrite its replacement status", async () => {
  const { document, app } = await setup();
  await app.startBlender();
  const oldGui = globalThis.__lastGui;
  await app.run();

  oldGui.state.deferReset = true;
  const pending = app.clearGeneratedObjects();
  for (let index = 0; index < 20 && !oldGui.state.pendingReset; index += 1) await new Promise(resolve => setImmediate(resolve));
  assert.equal(typeof oldGui.state.pendingReset?.reject, "function");

  app.closeBlenderEditor();
  await app.startBlender();
  const replacement = globalThis.__lastGui;
  assert.notEqual(replacement, oldGui);
  const replacementNote = document.querySelector("#runtime-note").textContent;
  oldGui.state.pendingReset.reject(new Error("late reset failure"));
  await pending;

  assert.equal(document.querySelector("#runtime-note").textContent, replacementNote);
  assert.equal(replacement.state.disposed, false);
  assert.equal(document.querySelector("#close-blender").disabled, false);
});

test("GUI initialization failure exposes the headless GLB path without claiming GUI success", async () => {
  const { document, app } = await setup({ guiOptions: { startError: "WebGPU unavailable" } });
  await app.startBlender();
  assert.equal(document.querySelector("#mode-glb").disabled, false);
  assert.match(document.querySelector("#runtime-note").textContent, /WebGPU.*GLB preview/i);
  assert.equal(document.querySelector("#glb-preview-host").hidden, false);
  await app.run();
  assert.equal(globalThis.__headlessCalls, 1);
  assert.match(document.querySelector("#phase").textContent, /run complete.*GLB available/i);
  assert.equal(document.querySelector("#phase").dataset.state, "ready");
});

test("a failed startup can retry without reloading and preserves the positive capability result", async () => {
  const { document, app } = await setup({ guiOptions: { startError: "temporary WebGPU device loss" } });
  await app.startBlender();
  const failedInstance = globalThis.__lastGui;
  assert.equal(failedInstance.state.disposed, true);
  assert.equal(document.querySelector("#mode-glb").getAttribute("aria-pressed"), "true");
  assert.equal(document.querySelector("#mode-blender").disabled, false);
  assert.match(document.querySelector("#start-blender").textContent, /retry.*blender/i);
  assert.match(document.querySelector("#runtime-note").textContent, /temporary WebGPU device loss/);
  const checksBeforeRetry = globalThis.__capabilityChecks;
  globalThis.__guiOptions.startError = null;
  await app.startBlender();
  assert.notEqual(globalThis.__lastGui, failedInstance);
  assert.equal(globalThis.__lastGui.state.ready, true);
  assert.equal(globalThis.__lastGui.state.created, 0);
  assert.equal(globalThis.__capabilityChecks, checksBeforeRetry, "a transient startup failure does not erase or recheck a known positive result");
});

test("fatal callback before invisible startup rejection resets state and permits retry", async () => {
  const { document, app } = await setup({ guiOptions: { startFatal: "WebGPU device failed during startup" } });
  await app.startBlender();
  const failedInstance = globalThis.__lastGui;
  assert.equal(failedInstance.state.disposed, true);
  assert.equal(document.querySelector("#start-blender").disabled, false);
  assert.match(document.querySelector("#start-blender").textContent, /retry.*blender/i);
  assert.equal(document.querySelector("#close-blender").disabled, true);
  assert.equal(document.querySelector("#mode-glb").getAttribute("aria-pressed"), "true");
  globalThis.__guiOptions.startFatal = null;
  await app.startBlender();
  assert.notEqual(globalThis.__lastGui, failedInstance);
  assert.equal(globalThis.__lastGui.state.ready, true);
  assert.equal(document.querySelector("#start-blender").disabled, true, "ready editor disables duplicate starts");
});

test("visible fatal startup stays blocked and the editor remains closable", async () => {
  const { document, app } = await setup({ guiOptions: { startFatal: "Visible Blender runtime failed.", visibleFatal: true } });
  await app.startBlender();
  assert.equal(globalThis.__lastGui.state.disposed, false);
  assert.equal(document.querySelector("#start-blender").disabled, true);
  assert.equal(document.querySelector("#close-blender").disabled, false);
});

test("a stale fatal callback from a disposed GUI cannot poison a later retry", async () => {
  const { document, app } = await setup({ guiOptions: { startFatal: "Temporary startup fatal." } });
  await app.startBlender();
  const oldInstance = globalThis.__lastGui;
  globalThis.__guiOptions.startFatal = null;
  await app.startBlender();
  const currentInstance = globalThis.__lastGui;
  oldInstance.emitFatal("Late fatal from disposed GUI.");
  assert.equal(globalThis.__lastGui, currentInstance);
  assert.equal(document.querySelector("#start-blender").disabled, true);
  assert.match(document.querySelector("#start-blender").textContent, /blender.*(ready|initialized)/i);
  assert.equal(document.querySelector("#close-blender").disabled, false);
});

test("a null WebGPU adapter keeps GLB selected and never imports Blender transport", async () => {
  const { document, app } = await setup({ capability: { supported: false, code: "no_adapter", reason: "requestAdapter returned null" } });
  assert.equal(document.querySelector("#mode-glb").getAttribute("aria-pressed"), "true");
  assert.equal(document.querySelector("#mode-blender").disabled, true);
  assert.match(document.querySelector("#viewport-message").textContent, /GLB.*preview/i);
  assert.ok(["Blender editor unavailable", "WebGPU", "GLB preview still works"].every(required => document.querySelector("#mode-help").textContent.includes(required)));
  assert.equal(globalThis.__guiTransportImports, 0);
  assert.equal(globalThis.__lastGui, null);
  await app.run();
  assert.equal(globalThis.__headlessCalls, 1);
  assert.equal(globalThis.__guiTransportImports, 0);
});

test("capability failures offer a fresh support check without importing Blender transport", async () => {
  for (const failure of [
    { supported: false, code: "no_adapter", reason: "No browser adapter is available." },
    { supported: false, code: "timeout", reason: "Support check timed out." },
    { supported: false, code: "worker_error", reason: "Support worker failed." },
    new Error("support probe rejected"),
  ]) {
    const { document, app } = await setup({ capability: failure });
    assert.equal(document.querySelector("#mode-glb").getAttribute("aria-pressed"), "true");
    assert.ok(["Blender editor unavailable", "GLB preview"].every(required => document.querySelector("#mode-help").textContent.includes(required)));
    assert.equal(document.querySelector("#start-blender").disabled, false);
    assert.match(document.querySelector("#start-blender").textContent, /check.*Blender support/i);
    assert.equal(document.querySelector("#start-blender").hidden, false, "the support recheck stays reachable while Blender mode is unavailable");
    for (const id of ["snapshot-glb", "clear-generated", "close-blender", "fullscreen-blender"]) {
      assert.equal(document.querySelector(`#${id}`).hidden, true, `${id} stays with Blender mode`);
    }
    assert.equal(globalThis.__guiTransportImports, 0);
    globalThis.__capability = { supported: true, code: "available", reason: "WebGPU is available." };
    await app.startBlender();
    assert.equal(globalThis.__guiTransportImports, 1, "transport loads only after the renewed positive probe");
    assert.equal(globalThis.__lastGui, null, "checking support does not start the Blender runtime");
    assert.match(document.querySelector("#start-blender").textContent, /start.*Blender/i);
    assert.equal(document.querySelector("#mode-blender").disabled, false, "a renewed positive probe makes Blender mode selectable");
    assert.equal(document.querySelector("#mode-blender").getAttribute("aria-pressed"), "true", "a positive recheck selects Blender mode");
    assert.equal(document.querySelector("#start-blender").hidden, false, "Start Blender stays visible in Blender mode");
  }
});

test("Blender startup failure falls back to a headless GLB result", async () => {
  const { document, app } = await setup({ guiOptions: { startError: "device was lost" } });
  await app.run();
  const failedStartup = globalThis.__lastGui;
  assert.equal(failedStartup.state.disposed, true, "a failed run-created startup is disposed before headless fallback");
  assert.equal(globalThis.__headlessCalls, 1);
  assert.equal(document.querySelector("#mode-glb").getAttribute("aria-pressed"), "true");
  assert.equal(document.querySelector("#download-scene").disabled, false);
  assert.match(document.querySelector("#phase").textContent, /run complete.*GLB preview/i);
  assert.match(document.querySelector("#runtime-note").textContent, /headless Blender.*GLB preview.*ready/i);
  assert.equal(document.querySelector("#start-blender").textContent, "Retry Blender");
  globalThis.__guiOptions.startError = null;
  await app.startBlender();
  assert.equal(globalThis.__lastGui.state.ready, true);
});

test("an empty headless fallback reports an empty scene", async () => {
  const { document, app } = await setup({ guiOptions: { startError: "device was lost" } });
  globalThis.__headlessRun = async () => ({ scene: { ...scene, objects: [] }, identity });
  await app.run();
  assert.match(document.querySelector("#phase").textContent, /empty scene/i);
  assert.match(document.querySelector("#runtime-note").textContent, /headless Blender.*empty scene/i);
  assert.equal(document.querySelector("#download-scene").disabled, true);
});

test("startup and headless fallback failures are both reported while the previous GLB remains", async () => {
  const { document, app } = await setup();
  app.setPreviewMode("glb", true);
  await app.run();
  const previousScene = globalThis.__lastPreviewScene;
  app.setPreviewMode("blender");
  globalThis.__guiOptions.startError = "editor device startup failed";
  globalThis.__headlessRun = async () => { globalThis.__headlessCalls += 1; throw new Error("headless Blender unavailable"); };
  await app.run();
  assert.equal(globalThis.__lastPreviewScene, previousScene);
  assert.match(document.querySelector("#runtime-note").textContent, /editor device startup failed/);
  assert.match(document.querySelector("#runtime-note").textContent, /headless Blender unavailable/);
  assert.match(document.querySelector("#diagnostics").textContent, /Headless GLB fallback failed/);
});

test("GUI transport failures before or after reported dispatch never rerun the source headlessly", async () => {
  for (const dispatchPoint of ["before-dispatch", "after-dispatch"]) {
    const { document, app } = await setup({ guiOptions: { createError: `${dispatchPoint} replacement failure`, createErrorAt: dispatchPoint } });
    await app.startBlender();
    await app.run();
    assert.equal(globalThis.__headlessCalls, 0, `${dispatchPoint} failure must not risk a second mutation`);
    assert.equal(globalThis.__rustCalls, 1);
    assert.equal(document.querySelector("#mode-glb").getAttribute("aria-pressed"), "true");
    assert.match(document.querySelector("#diagnostics").textContent, new RegExp(dispatchPoint));
  }
});

test("a positive capability probe respects an explicit GLB choice made while the probe is pending", async () => {
  let finishProbe;
  const { document, app, prepare } = await setup({ capability: new Promise(resolve => { finishProbe = resolve; }), waitForPrepare: false });
  app.setPreviewMode("glb", true);
  finishProbe({ supported: true, code: "available", reason: "adapter available" });
  await prepare;
  assert.equal(document.querySelector("#mode-glb").getAttribute("aria-pressed"), "true");
  assert.equal(document.querySelector("#mode-blender").disabled, false);
  assert.equal(globalThis.__guiTransportImports, 1);
});

test("Rust and Python keep separate drafts and dispatch to their matching Blender paths", async () => {
  const { document, app } = await setup();
  await app.startBlender();
  const editor = document.querySelector("#source-editor");
  const language = document.querySelector("#language-select");
  editor.value = "fn main() { println!(\"rust draft\"); }";
  language.value = "python";
  language.dispatch("change");
  assert.match(document.querySelector("#runtime-note").textContent, /can change any scene object/);
  assert.match(document.querySelector("#runtime-note").textContent, /cleanup covers generated objects only/i);
  assert.match(editor.value, /import bpy/);
  editor.value = "print('python draft')";
  await app.run();
  assert.equal(globalThis.__rustCalls, 0);
  assert.equal(globalThis.__pythonCalls, 1);
  assert.equal(globalThis.__lastGui.state.pythonSource, "print('python draft')");
  language.value = "rust";
  language.dispatch("change");
  assert.equal(editor.value, "fn main() { println!(\"rust draft\"); }");
  language.value = "python";
  language.dispatch("change");
  assert.equal(editor.value, "print('python draft')");
  assert.deepEqual(JSON.parse(globalThis.__draftStorage.get("blr-playground-rust-draft-v2:one")), {
    schema: "blr-rust-draft-v2", source: "fn main() { println!(\"rust draft\"); }", entryPoint: "scene",
  });
  assert.equal(globalThis.__draftStorage.get("blr-playground-python-draft-v1:one"), "print('python draft')");
  app.setPreviewMode("glb");
  await app.run();
  assert.equal(globalThis.__pythonCalls, 2);
  assert.equal(globalThis.__headlessCalls, 0);
});

test("a Python exception reports its traceback and retains the previous generated lease", async () => {
  const { document, app } = await setup({ pythonResult: { ok: false, scene: null, stdout: "python stdout before failure", stderr: "UserWarning: authored warning", traceback: "RuntimeError: rejected", identity } });
  await app.startBlender();
  const gui = globalThis.__lastGui;
  await app.run();
  const lease = gui.state.lease;
  const language = document.querySelector("#language-select");
  language.value = "python";
  language.dispatch("change");
  await app.run();
  assert.equal(gui.state.lease, lease);
  assert.equal(gui.state.created, 1);
  assert.match(document.querySelector("#diagnostics").textContent, /\[python stdout\] python stdout before failure/);
  assert.match(document.querySelector("#diagnostics").textContent, /\[python stderr\] UserWarning: authored warning/);
  assert.match(document.querySelector("#diagnostics").textContent, /RuntimeError: rejected/);
  assert.match(document.querySelector("#runtime-note").textContent, /previous generated Blender scene remains editable/i);
});

test("explicit GLB Python failures show bounded output once and render markup as text", async () => {
  const longStderr = "W".repeat(13000);
  const markup = "<script>window.testInjected = true</script>";
  const { document, app } = await setup({
    pythonResult: { ok: false, scene: null, stdout: markup, stderr: longStderr, traceback: "RuntimeError: rejected", identity },
  });
  const language = document.querySelector("#language-select");
  language.value = "python";
  language.dispatch("change");
  app.setPreviewMode("glb", true);
  await app.run();

  const diagnostics = document.querySelector("#diagnostics");
  const output = diagnostics.textContent;
  const count = pattern => [...output.matchAll(pattern)].length;
  assert.equal(globalThis.__pythonCalls, 1);
  assert.equal(count(/\[python stdout\]/g), 1);
  assert.equal(count(/\[python stderr\]/g), 1);
  assert.equal(count(/\[python traceback\]/g), 1);
  assert.equal(count(/\[error\] Python execution failed in Blender/g), 1);
  assert.ok(output.includes(markup));
  assert.equal(diagnostics.innerHTML, undefined, "Python output is assigned as text, not parsed as markup");
  const stderrLine = output.split("\n").find(line => line.startsWith("[python stderr]"));
  assert.equal(stderrLine, `[python stderr] ${longStderr.slice(0, 12000)} … [output truncated]`);
});

test("headless Python fallback reports stdout, stderr, and traceback on success and failure", async () => {
  for (const ok of [true, false]) {
    const pythonResult = {
      ok,
      scene: ok ? scene : null,
      stdout: "headless python stdout",
      stderr: "UserWarning: headless authored warning",
      traceback: ok ? "" : "RuntimeError: headless failure",
      identity,
    };
    const { document, app } = await setup({ guiOptions: { startError: "editor startup failed" }, pythonResult });
    const language = document.querySelector("#language-select");
    language.value = "python";
    language.dispatch("change");
    await app.run();
    const output = document.querySelector("#diagnostics").textContent;
    assert.match(output, /\[python stdout\] headless python stdout/);
    assert.match(output, /\[python stderr\] UserWarning: headless authored warning/);
    if (ok) {
      assert.match(document.querySelector("#phase").textContent, /run complete.*GLB preview/i);
    } else {
      assert.match(output, /RuntimeError: headless failure/);
      assert.match(document.querySelector("#runtime-note").textContent, /Headless GLB fallback failed: Python execution failed/i);
    }
  }
});

test("compile and replacement failures preserve the previous editable scene", async () => {
  let failCompile = false;
  const { document, app } = await setup({ compile: async () => failCompile ? { ok: false, exitCode: 1, stage: "compile", stderr: "bad source" } : compiledResult() });
  await app.startBlender();
  const gui = globalThis.__lastGui;
  await app.run();
  const lease = gui.state.lease;
  failCompile = true;
  await app.run();
  assert.equal(gui.state.created, 1);
  assert.equal(gui.state.lease, lease);
  assert.match(document.querySelector("#runtime-note").textContent, /previous generated Blender scene remains editable/i);
  failCompile = false;
  globalThis.__guiOptions.createError = "replacement rejected";
  await app.run();
  assert.equal(gui.state.created, 1);
  assert.equal(gui.state.lease, lease);
  assert.match(document.querySelector("#runtime-note").textContent, /workspace remains open/i);
});

test("loading progress aggregates known bytes, stays indeterminate for unknown work, and ignores canceled reports", async () => {
  let finishCompile;
  let report;
  const { document, app } = await setup({ compile: (source, options) => {
    report = options.onProgress;
    return new Promise(resolve => { finishCompile = resolve; });
  } });
  const pending = app.run();
  for (let index = 0; index < 20 && !report; index += 1) await new Promise(resolve => setImmediate(resolve));
  const bar = document.querySelector("#loading-progress-bar");
  report({ phase: "fetch", asset: "rustc", state: "update", loadedBytes: 1024 * 1024, totalBytes: 2 * 1024 * 1024, source: "network-or-cache", error: null });
  report({ phase: "fetch", asset: "sysroot", state: "update", loadedBytes: 1024 * 1024, totalBytes: 2 * 1024 * 1024, source: "network-or-cache", error: null });
  assert.equal(document.querySelector("#loading-progress").hidden, false);
  assert.equal(bar.value, 50);
  assert.match(document.querySelector("#loading-progress-amount").textContent, /2\.0 MiB of 4\.0 MiB/);
  report({ phase: "fetch", asset: "sysroot", state: "update", loadedBytes: 2 * 1024 * 1024, totalBytes: null, source: "network-or-cache", error: null });
  assert.equal(bar.getAttribute("value"), null);
  assert.match(document.querySelector("#loading-progress-amount").textContent, /total size unknown/);
  report({ phase: "fetch", asset: "compiler-manifest", state: "complete", loadedBytes: null, totalBytes: null, source: "memory-cache", error: null });
  assert.match(document.querySelector("#loading-progress-amount").textContent, /reused from memory/);
  report({ phase: "execute", asset: "rust-guest", state: "start", loadedBytes: null, totalBytes: null, source: "work", error: null });
  assert.equal(document.querySelector("#loading-progress-label").textContent, "Running source");
  assert.equal(bar.getAttribute("value"), null);
  app.cancel();
  assert.equal(document.querySelector("#loading-progress").hidden, true);
  report({ phase: "fetch", asset: "rustc", state: "complete", loadedBytes: 2 * 1024 * 1024, totalBytes: 2 * 1024 * 1024, source: "network-or-cache", error: null });
  assert.equal(document.querySelector("#loading-progress").hidden, true);
  finishCompile(compiledResult());
  await pending;
});

test("a Rust run reuses the verified example/helper inputs already loaded by the UI", async () => {
  const { app } = await setup({ compile: async (source, options) => {
    assert.equal(options.exampleInputs, globalThis.__exampleInputs);
    return compiledResult();
  } });
  await app.run();
  assert.equal(globalThis.__lastGui.state.created, 1);
});

test("asset failure clears progress and reports the fetch error", async () => {
  const { document, app } = await setup({ compile: async (source, options) => {
    options.onProgress({ phase: "fetch", asset: "sysroot", state: "error", loadedBytes: 0, totalBytes: null, source: "network-or-cache", error: "connection lost" });
    throw new Error("connection lost");
  } });
  await app.run();
  assert.equal(document.querySelector("#loading-progress").hidden, true);
  assert.equal(document.querySelector("#phase").dataset.state, "error");
  assert.match(document.querySelector("#runtime-note").textContent, /connection lost/);
});

test("Python Stop keeps a dispatched run busy when close is declined and closes Blender when confirmed", async () => {
  const { document, window, app } = await setup({ guiOptions: { deferPython: true } });
  await app.startBlender();
  const gui = globalThis.__lastGui;
  const language = document.querySelector("#language-select");
  language.value = "python";
  language.dispatch("change");
  const pending = app.run();
  for (let index = 0; index < 20 && !gui.state.pendingPython; index += 1) await new Promise(resolve => setImmediate(resolve));
  assert.equal(typeof gui.state.pendingPython?.reject, "function");
  assert.match(document.querySelector("#cancel-button").textContent, /Stop Python/);
  window.confirm = () => false;
  app.cancel();
  assert.notEqual(app.activeRun, null);
  assert.equal(document.querySelector("#cancel-button").hidden, false);
  assert.equal(gui.state.disposed, false);
  window.confirm = message => message.includes("Close the editor runtime") && message.includes("Unsaved Blender edits");
  app.cancel();
  await pending;
  assert.equal(gui.state.disposed, true);
  assert.equal(document.querySelector("#cancel-button").hidden, true);
  assert.match(document.querySelector("#runtime-note").textContent, /Python stopped when Blender closed.*Unsaved editor changes were discarded/i);
});

test("closing Blender keeps a dispatched Python run and editor open when Stop is declined", async () => {
  const { document, window, app } = await setup({ guiOptions: { deferPython: true } });
  await app.startBlender();
  const gui = globalThis.__lastGui;
  document.querySelector("#language-select").value = "python";
  document.querySelector("#language-select").dispatch("change");
  const pending = app.run();
  for (let index = 0; index < 20 && !gui.state.pendingPython; index += 1) await new Promise(resolve => setImmediate(resolve));
  assert.equal(typeof gui.state.pendingPython?.reject, "function");

  let confirmation = 0;
  window.confirm = () => ++confirmation === 1;
  app.closeBlenderEditor();

  assert.equal(confirmation, 2, "close asks for both unsaved edits and Python stop");
  assert.notEqual(app.activeRun, null, "declined Stop leaves the Python run active");
  assert.equal(gui.state.disposed, false);
  assert.equal(gui.state.disposeCount, 0);
  assert.equal(document.querySelector("#cancel-button").hidden, false);
  assert.equal(document.querySelector("#blender-gui-host").hidden, false);

  window.confirm = () => true;
  app.cancel();
  await pending;
});

test("closing Blender after confirming Python Stop disposes once and leaves retry available", async () => {
  const { document, window, app } = await setup({ guiOptions: { deferPython: true } });
  await app.startBlender();
  const gui = globalThis.__lastGui;
  document.querySelector("#language-select").value = "python";
  document.querySelector("#language-select").dispatch("change");
  const pending = app.run();
  for (let index = 0; index < 20 && !gui.state.pendingPython; index += 1) await new Promise(resolve => setImmediate(resolve));
  assert.equal(typeof gui.state.pendingPython?.reject, "function");

  window.confirm = () => true;
  let closeError;
  try { app.closeBlenderEditor(); } catch (error) { closeError = error; }
  assert.equal(closeError?.message, undefined);
  await pending;

  assert.equal(gui.state.disposed, true);
  assert.equal(gui.state.disposeCount, 1);
  assert.equal(app.activeRun, null);
  assert.equal(document.querySelector(".run-panel").getAttribute("aria-busy"), "false");
  assert.equal(document.querySelector("#cancel-button").hidden, true);
  assert.equal(document.querySelector("#run-button").disabled, false);

  globalThis.__guiOptions.deferPython = false;
  await app.run();
  assert.equal(globalThis.__pythonCalls, 2);
  assert.equal(globalThis.__lastGui.state.disposed, false);
  assert.equal(app.activeRun, null);
});

test("closing Blender during Rust compilation cancels the run and disposes the editor once", async () => {
  let finishCompile;
  const { document, window, app } = await setup({ compile: () => new Promise(resolve => { finishCompile = resolve; }) });
  await app.startBlender();
  const gui = globalThis.__lastGui;
  const pending = app.run();
  for (let index = 0; index < 20 && !finishCompile; index += 1) await new Promise(resolve => setImmediate(resolve));
  assert.equal(typeof finishCompile, "function");

  window.confirm = () => true;
  app.closeBlenderEditor();
  finishCompile(compiledResult());
  await pending;

  assert.equal(gui.state.disposed, true);
  assert.equal(gui.state.disposeCount, 1);
  assert.equal(app.activeRun, null);
  assert.equal(document.querySelector("#cancel-button").hidden, true);
});

test("GUI scene creation failure keeps the editor open and offers the headless GLB route", async () => {
  const { document, app } = await setup({ guiOptions: { createError: "owner-thread request failed" } });
  await app.startBlender();
  await app.run();
  assert.equal(globalThis.__headlessCalls, 0);
  assert.equal(document.querySelector("#blender-gui-host").hidden, false);
  assert.match(document.querySelector("#runtime-note").textContent, /Switch to GLB preview/);
  app.setPreviewMode("glb");
  await app.run();
  assert.equal(globalThis.__headlessCalls, 1);
});

test("cancel during compile leaves the open Blender editor and its lease untouched", async () => {
  let finishCompile;
  let compileCount = 0;
  const { document, app } = await setup({ compile: () => {
    compileCount += 1;
    return compileCount === 1 ? Promise.resolve(compiledResult()) : new Promise(resolve => { finishCompile = resolve; });
  } });
  await app.startBlender();
  const gui = globalThis.__lastGui;
  await app.run();
  assert.equal(gui.state.lease, "lease-1");
  app.setPreviewMode("glb");
  const pending = app.run();
  assert.equal(document.querySelector("#mode-glb").disabled, true);
  for (let index = 0; index < 20 && !finishCompile; index += 1) await new Promise(resolve => setImmediate(resolve));
  assert.equal(typeof finishCompile, "function");
  app.cancel();
  finishCompile(compiledResult());
  await pending;
  assert.equal(document.querySelector("#mode-glb").disabled, false);
  assert.equal(gui.state.created, 1);
  assert.equal(gui.state.lease, "lease-1");
  assert.equal(gui.state.disposed, false);
  assert.equal(document.querySelector("#blender-gui-host").hidden, true);
  app.setPreviewMode("blender");
  assert.equal(document.querySelector("#blender-gui-host").hidden, false);
  assert.match(document.querySelector("#preview-badge").textContent, /Blender scene ready/i);
});

test("a dispatched create that completes after cancellation becomes the visible active lease", async () => {
  const { document, app } = await setup({ guiOptions: { deferCreate: true } });
  await app.startBlender();
  const gui = globalThis.__lastGui;
  const pending = app.run();
  for (let index = 0; index < 20 && !gui.state.pendingCreate; index += 1) await new Promise(resolve => setImmediate(resolve));
  assert.equal(typeof gui.state.pendingCreate?.resolve, "function");
  app.cancel();
  await pending;
  assert.equal(gui.state.lease, null);
  gui.finishCreate();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(gui.state.lease, "lease-1");
  assert.match(document.querySelector("#preview-badge").textContent, /Blender scene ready/i);
  assert.match(document.querySelector("#runtime-note").textContent, /finished in Blender after cancellation/i);
  assert.equal(document.querySelector("#snapshot-glb").disabled, false);
  assert.equal(document.querySelector("#clear-generated").disabled, false);
  await app.run();
  assert.equal(gui.state.created, 2, "a late lease can be replaced after reconciliation");
  assert.equal(gui.state.lease, "lease-2");
});

test("document invalidation keeps Blender mode and restores create after ready recovery", async () => {
  const { document, app } = await setup();
  await app.startBlender();
  const gui = globalThis.__lastGui;
  await app.run();
  await app.snapshotBlenderScene();
  app.setPreviewMode("blender");
  gui.invalidateDocument();
  assert.equal(document.querySelector("#blender-gui-host").hidden, false);
  assert.equal(document.querySelector("#mode-blender").getAttribute("aria-pressed"), "true");
  assert.match(document.querySelector("#runtime-note").textContent, /waiting to reconnect/i);
  app.setPreviewMode("glb");
  assert.match(document.querySelector("#mode-help").textContent, /previous Blender document/i);
  app.setPreviewMode("blender");
  await app.run();
  assert.equal(gui.state.created, 1, "Rust dispatch waits while the document is invalidated");
  gui.resumeDocument();
  assert.match(document.querySelector("#runtime-note").textContent, /Blender reconnected/i);
  await app.run();
  assert.equal(gui.state.created, 2);
  assert.match(document.querySelector("#preview-badge").textContent, /Blender scene ready/i);
});

test("document invalidation without a GLB snapshot withdraws the Blender scene-ready badge", async () => {
  const { document, app } = await setup();
  await app.startBlender();
  const gui = globalThis.__lastGui;
  await app.run();
  assert.match(document.querySelector("#preview-badge").textContent, /Blender scene ready/i);
  gui.invalidateDocument();
  assert.doesNotMatch(document.querySelector("#preview-badge").textContent, /scene ready/);
  assert.match(document.querySelector("#preview-badge").textContent, /document changed · no generated scene/i);
  app.setPreviewMode("glb");
  app.setPreviewMode("blender");
  assert.match(document.querySelector("#preview-badge").textContent, /document changed · no generated scene/i);
  gui.resumeDocument();
  assert.match(document.querySelector("#preview-badge").textContent, /no generated scene/i);
  await app.run();
  assert.match(document.querySelector("#preview-badge").textContent, /Blender scene ready/i);
});

test("closing Blender requires the unsaved-edits warning confirmation", async () => {
  const { window, app } = await setup();
  await app.startBlender();
  const gui = globalThis.__lastGui;
  window.confirm = () => false;
  app.closeBlenderEditor();
  assert.equal(gui.state.disposed, false);
  window.confirm = message => message.includes("Unsaved Blender edits will be lost");
  app.closeBlenderEditor();
  assert.equal(gui.state.disposed, true);
});

test("fatal transport keeps the editor owned and closable while preserving only a stale GLB fallback", async () => {
  const { document, app } = await setup();
  await app.startBlender();
  const gui = globalThis.__lastGui;
  await app.run();
  assert.match(document.querySelector("#phase").textContent, /run complete.*Blender scene ready/i);
  gui.poison();
  assert.equal(document.querySelector("#phase").textContent, "Last run complete · Blender scene state uncertain");
  assert.equal(document.querySelector("#phase").dataset.state, "error");
  assert.equal(document.querySelector("#scene-stats-label").textContent, "Last validated snapshot geometry");
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(document.querySelector("#blender-gui-host").hidden, false);
  assert.doesNotMatch(document.querySelector("#preview-badge").textContent, /scene ready/);
  assert.match(document.querySelector("#preview-badge").textContent, /state uncertain/i);
  assert.equal(document.querySelector("#close-blender").disabled, false);
  assert.equal(document.querySelector("#start-blender").disabled, true);
  assert.equal(document.querySelector("#snapshot-glb").disabled, true);
  assert.equal(document.querySelector("#clear-generated").disabled, true);
  assert.match(document.querySelector("#runtime-note").textContent, /state is uncertain/i);
  assert.equal(gui.state.disposed, false);
  app.setPreviewMode("blender");
  assert.equal(document.querySelector("#blender-gui-host").hidden, false);
  assert.match(document.querySelector("#preview-badge").textContent, /state uncertain/i);
  app.setPreviewMode("glb");
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(document.querySelector("#glb-preview-host").hidden, false);
  assert.match(document.querySelector("#preview-badge").textContent, /out of date/i);
  assert.match(document.querySelector("#mode-help").textContent, /state is uncertain/i);
  app.closeBlenderEditor();
  assert.equal(gui.state.disposed, true);
  assert.equal(document.querySelector("#glb-preview-host").hidden, false);
});


test("diagnostics group explicit classes in first appearance order and preserve capped text", async () => {
  const { document, app } = await setup({ compile: async (source, options) => {
    options.onOutput({ stream: "stderr", text: "first compiler" });
    options.onStatus("Running compiled Rust guest");
    options.onOutput({ stream: "stdout", text: "guest <script>text</script>" });
    options.onOutput({ stream: "stderr", text: "last guest" });
    return compiledResult();
  } });
  app.setPreviewMode("glb");
  await app.run();
  const output = document.querySelector("#diagnostics");
  const groups = output.children;
  assert.deepEqual(groups.map(group => group.children[0].textContent.split(" · ")[0]), ["Source", "Compiler", "Guest", "Blender", "Preview"]);
  for (const group of groups) {
    assert.equal(group.tagName, "details");
    assert.equal(group.open, true);
    assert.equal(group.children[0].tagName, "summary");
    assert.equal(group.children[1].tagName, "pre");
    assert.ok(group.children[1].children.every(child => child.tagName === "#text"), "output remains text-only");
    const count = Number(group.children[0].textContent.split(" · ")[1]);
    assert.ok(count > 0);
  }
  const guest = groups.find(group => group.children[0].textContent.startsWith("Guest"));
  assert.ok(guest.textContent.indexOf("guest <script>text</script>") < guest.textContent.indexOf("last guest"));
  assert.equal(guest.innerHTML, undefined);
  assert.match(output.textContent, /\[stderr\] first compiler/);
  // Saturate with complete output chunks: old entries go first, headers are outside the cap.
  const saturated = await setup({ compile: async (source, options) => {
    for (let index = 0; index < 40; index++) options.onOutput({ stream: "stderr", text: `${index}:` + "x".repeat(3990) });
    return { ok: false, stage: "compile", exitCode: 1, stderr: "fallback should not repeat" };
  } });
  await saturated.app.run();
  const panel = saturated.document.querySelector("#diagnostics");
  const entries = panel.children.flatMap(group => group.children[1].textContent.trimEnd().split("\n"));
  assert.ok(entries.join("\n").length <= 48 * 1024);
  assert.ok(!panel.textContent.includes("[stderr] 0:"));
  assert.match(panel.textContent, /\[stderr\] 39:/);
  assert.ok(!panel.textContent.includes("fallback should not repeat"));
});

const foldsOf = group => group.children.filter(child => child.className === "diagnostic-fold");
const groupNamed = (output, name) => output.children.find(group => group.children[0].textContent.startsWith(`${name} · `));
const LINKER_START = 'Linking using LC_ALL="C" VSLANG="1033" "wasm-ld" "-flavor" "wasm" "--export" "__main_void" "/target/main.main.rcgu.o" "';
const LINKER_REST = '/sysroot/lib/rustlib/wasm32-wasip1/lib/libstd-915de2a49f0ab168.rlib" "-o" "/target/main.wasm"';
const BENIGN_STARTUP = [
  ["stderr", "blf_load_font_default: 'fonts' data path not found for 'Inter.woff2', will not be able to display text\n"],
  ["stderr", 'Font data directory "fonts/" could not be detected!\n'],
  ["stderr", "Unable to find the Python binary, the multiprocessing module may not be functional!\n"],
  ["stdout", "Freestyle: couldn't find 'scripts/freestyle/modules', Freestyle won't work properly.\n"],
  ["stdout", "Internal error: /assets/5.2/scripts/addons_core was not found!\n"],
  ["stdout", 'Add-on not loaded: "io_scene_fbx", cause: No module named \'io_scene_fbx\'\nAdd-on not loaded: "bl_pkg", cause: No module named \'bl_pkg\'\n'],
];

test("benign Blender startup notices and the linker command fold behind closed counted toggles", async () => {
  const { document, app } = await setup({ compile: async (source, options) => {
    options.onOutput({ stream: "stdout", text: LINKER_START });
    options.onOutput({ stream: "stderr", text: "warning: unused variable: `x`\n" });
    options.onOutput({ stream: "stdout", text: LINKER_REST });
    options.onOutput({ stream: "stdout", text: "\n" });
    options.onOutput({ stream: "stdout", text: "compiler stdout after the command\n" });
    options.onOutput({ stream: "stderr", text: "error[E0425]: cannot find value `y` in this scope\n" });
    options.onStatus("Running compiled Rust guest");
    options.onOutput({ stream: "stdout", text: 'Linking using "wasm-ld" printed by the guest\n' });
    options.onOutput({ stream: "stderr", text: 'Add-on not loaded: "guest", cause: printed by the guest\n' });
    return compiledResult();
  } });
  const output = document.querySelector("#diagnostics");
  let reopened;
  globalThis.__headlessRun = async (commands, options) => {
    options.onOutput({ stream: "stdout", text: "Blender 5.2.2 LTS (hash d13f752e3b9c built 2026-10-20 22:57:02)\n" });
    for (const [stream, text] of BENIGN_STARTUP) options.onOutput({ stream, text });
    // A toggle the user opens stays open while later output updates the panel.
    reopened = foldsOf(groupNamed(output, "Blender"))[0];
    reopened.open = true;
    options.onOutput({ stream: "stdout", text: "\n" });
    options.onOutput({ stream: "stdout", text: 'Add-on not loaded: "pose_library", cause: No module named \'pose_library\'\nTraceback (most recent call last):\n' });
    options.onOutput({ stream: "stderr", text: 'Add-on not loaded: "io_anim_bvh", cause: [error] import failed\n' });
    options.onOutput({ stream: "stderr", text: "error: Add-on not loaded\n" });
    options.onOutput({ stream: "stdout", text: "Blender quit\n" });
    return { scene, identity };
  };
  app.setPreviewMode("glb");
  await app.run();

  const compiler = groupNamed(output, "Compiler");
  assert.equal(compiler.children[0].textContent, "Compiler · 7\n", "group counts include folded entries");
  assert.deepEqual(compiler.children.map(child => child.className === "diagnostic-fold" ? `fold:${child.children[0].textContent}` : child.tagName), [
    "summary", "fold:Linker command · 1\n", "pre", "fold:Linker command · 2\n", "pre",
  ], "consecutive folded entries share one toggle without reordering the group");
  const [linkerStart, linkerRest] = foldsOf(compiler);
  assert.equal(linkerStart.children[1].textContent, `[stdout] ${LINKER_START}\n`);
  assert.equal(linkerRest.children[1].textContent, `[stdout] ${LINKER_REST}\n[stdout] \n`);
  assert.equal(compiler.children[2].textContent, "[stderr] warning: unused variable: `x`\n", "warnings between linker chunks stay visible");
  assert.equal(compiler.children[4].textContent, "[stdout] compiler stdout after the command\n[stderr] error[E0425]: cannot find value `y` in this scope\n[compile] Success · test\n");

  const blender = groupNamed(output, "Blender");
  const [benign, ...otherBlenderFolds] = foldsOf(blender);
  assert.deepEqual(otherBlenderFolds, []);
  assert.equal(benign.children[0].textContent, "Benign Blender startup notices · 6\n");
  assert.equal(benign.children[1].textContent, BENIGN_STARTUP.map(([stream, text]) => `[${stream}] ${text.trimEnd()}`).join("\n") + "\n");
  assert.equal(benign, reopened, "later output updates the opened toggle in place");
  assert.equal(benign.open, true, "a user-opened toggle stays open while output streams");
  assert.equal(linkerStart.open, false);
  assert.equal(linkerRest.open, false);
  const visibleBlender = blender.children.filter(child => child.tagName === "pre").map(child => child.textContent).join("");
  for (const line of ["[stdout] Blender 5.2.2 LTS", "[stdout] \n", "Traceback (most recent call last):", "[error] import failed", "[stderr] error: Add-on not loaded", "[stdout] Blender quit"]) {
    assert.ok(visibleBlender.includes(line), `${line} stays visible`);
  }

  for (const name of ["Source", "Guest", "Preview"]) assert.deepEqual(foldsOf(groupNamed(output, name)), [], `${name} output never folds`);
  const guestText = groupNamed(output, "Guest").textContent;
  assert.match(guestText, /\[stdout\] Linking using "wasm-ld" printed by the guest/);
  assert.match(guestText, /\[guest boundary\] /);
  assert.match(guestText, /\[guest boundary summary\] /);
  for (const pre of output.children.flatMap(group => [group, ...foldsOf(group)]).flatMap(node => node.children.filter(child => child.tagName === "pre"))) {
    assert.ok(pre.children.every(child => child.tagName === "#text"), "output remains text-only");
  }
  const lines = output.textContent.split("\n");
  for (const entry of [`[stdout] ${LINKER_START}`, `[stdout] ${LINKER_REST}`, "[stdout] Internal error: /assets/5.2/scripts/addons_core was not found!", "[compile] Success · test"]) {
    assert.ok(lines.includes(entry), `textContent keeps ${entry} complete on its own line`);
  }
  assert.equal(output.innerHTML, undefined);
});

test("linker folding requires wasm-ld and ends at the command's newline or a diagnostic", async () => {
  const { document, app } = await setup({ compile: async (source, options) => {
    options.onOutput({ stream: "stdout", text: 'Linking using "cc" "/target/main.o"\n' });
    options.onOutput({ stream: "stdout", text: 'Linking using "wasm-ld" "/target/main.o"\n' });
    options.onOutput({ stream: "stdout", text: '"/target/after-newline.o"' });
    options.onOutput({ stream: "stdout", text: 'Linking using "wasm-ld" "/target/main.o"\nnote: text after the command' });
    options.onOutput({ stream: "stdout", text: 'Linking using "wasm-ld" "/target/main.o" "' });
    options.onOutput({ stream: "stdout", text: "error: linker produced a diagnostic" });
    options.onOutput({ stream: "stdout", text: '"/target/after-diagnostic.o"\n' });
    return compiledResult();
  } });
  app.setPreviewMode("glb");
  await app.run();
  const compiler = groupNamed(document.querySelector("#diagnostics"), "Compiler");
  assert.deepEqual(foldsOf(compiler).map(fold => fold.children[1].textContent), [
    '[stdout] Linking using "wasm-ld" "/target/main.o"\n',
    '[stdout] Linking using "wasm-ld" "/target/main.o" "\n',
  ]);
  const visible = compiler.children.filter(child => child.tagName === "pre").map(child => child.textContent).join("");
  for (const text of ['Linking using "cc"', '"/target/after-newline.o"', "note: text after the command", "error: linker produced a diagnostic", '"/target/after-diagnostic.o"']) {
    assert.ok(visible.includes(text), `${text} stays visible`);
  }
});

test("the diagnostics cap counts folded entries while fold summaries stay outside it", async () => {
  const { document, app } = await setup({ compile: async (source, options) => {
    options.onOutput({ stream: "stdout", text: 'Linking using "wasm-ld" ' });
    for (let index = 0; index < 20; index++) options.onOutput({ stream: "stdout", text: `"/sysroot/${index}.rlib" ` + "x".repeat(3970) });
    options.onOutput({ stream: "stdout", text: "\n" });
    return compiledResult();
  } });
  app.setPreviewMode("glb");
  await app.run();
  const output = document.querySelector("#diagnostics");
  const compiler = groupNamed(output, "Compiler");
  const [fold, ...others] = foldsOf(compiler);
  assert.deepEqual(others, []);
  assert.ok(!output.textContent.includes("Linking using"), "the oldest entry was evicted");
  assert.ok(fold.children[1].textContent.startsWith('[stdout] "/sysroot/'), "continuations stay folded after their start is evicted");
  assert.match(output.textContent, /\/sysroot\/19\.rlib/);
  const entries = output.children.flatMap(group => [group, ...foldsOf(group)])
    .flatMap(node => node.children.filter(child => child.tagName === "pre")).map(pre => pre.textContent.slice(0, -1));
  assert.ok(entries.join("\n").length <= 48 * 1024, "serialized entry history stays within 48 Ki");
  const count = Number(fold.children[0].textContent.match(/^Linker command · (\d+)\n$/)[1]);
  assert.equal(count, fold.children[1].textContent.trimEnd().split("\n").length);
  assert.ok(count < 22);
});

test("an opened fold stays open after the diagnostics cap evicts its first entry", async () => {
  let output;
  const { document, app } = await setup({ compile: async (source, options) => {
    options.onOutput({ stream: "stdout", text: 'Linking using "wasm-ld" ' });
    for (let index = 0; index < 3; index++) options.onOutput({ stream: "stdout", text: `"/sysroot/${index}.rlib" ` + "x".repeat(3970) });
    foldsOf(groupNamed(output, "Compiler"))[0].open = true;
    for (let index = 3; index < 20; index++) options.onOutput({ stream: "stdout", text: `"/sysroot/${index}.rlib" ` + "x".repeat(3970) });
    options.onOutput({ stream: "stdout", text: "\n" });
    return compiledResult();
  } });
  output = document.querySelector("#diagnostics");
  app.setPreviewMode("glb");
  await app.run();
  assert.ok(!output.textContent.includes("Linking using"), "the fold's first entry was evicted");
  const [fold, ...others] = foldsOf(groupNamed(output, "Compiler"));
  assert.deepEqual(others, []);
  assert.equal(fold.open, true);
});

test("streamed diagnostics append to the open run instead of rebuilding the panel", async () => {
  let output;
  const observed = {};
  const { document, app } = await setup({ compile: async (source, options) => {
    options.onOutput({ stream: "stdout", text: "first\n" });
    const compiler = groupNamed(output, "Compiler");
    const sourceGroup = groupNamed(output, "Source");
    const pre = compiler.children[1];
    const createElement = document.createElement;
    const createTextNode = document.createTextNode;
    let created = 0;
    let textNodes = 0;
    document.createElement = tag => { created += 1; return createElement.call(document, tag); };
    document.createTextNode = text => { textNodes += 1; return createTextNode.call(document, text); };
    for (let index = 0; index < 50; index++) options.onOutput({ stream: "stdout", text: `line ${index}\n` });
    document.createElement = createElement;
    document.createTextNode = createTextNode;
    Object.assign(observed, {
      created,
      textNodes,
      compilerKept: groupNamed(output, "Compiler") === compiler,
      sourceKept: groupNamed(output, "Source") === sourceGroup,
      preKept: compiler.children[1] === pre,
      summary: compiler.children[0].textContent,
      text: pre.textContent,
    });
    return compiledResult();
  } });
  output = document.querySelector("#diagnostics");
  app.setPreviewMode("glb");
  await app.run();
  assert.equal(observed.created, 0, "appending to the open run creates no elements");
  assert.equal(observed.textNodes, 50, "each streamed entry gets one text node");
  assert.equal(observed.compilerKept, true, "the open group element is kept");
  assert.equal(observed.sourceKept, true, "other groups are not rebuilt");
  assert.equal(observed.preKept, true, "the open run element is kept");
  assert.equal(observed.summary, "Compiler · 51\n");
  assert.equal(observed.text, ["first", ...Array.from({ length: 50 }, (_, index) => `line ${index}`)].map(line => `[stdout] ${line}\n`).join(""));
});

test("diagnostics cap evicts the first text node from a long run", async () => {
  let firstNode;
  let run;
  const { document, app } = await setup({ compile: async (_source, options) => {
    options.onOutput({ stream: "stdout", text: "first\n" });
    run = groupNamed(document.querySelector("#diagnostics"), "Compiler").children[1];
    firstNode = run.children[0];
    assert.ok(firstNode, "diagnostic entries are individual text nodes");
    for (let index = 0; index < 520; index++) options.onOutput({ stream: "stdout", text: `line ${index} ${"x".repeat(100)}\n` });
    return compiledResult();
  } });
  app.setPreviewMode("glb");
  await app.run();
  assert.ok(run.children.length < 521, "the capped history evicts old entry nodes");
  assert.ok(!run.children.includes(firstNode), "the oldest entry node was removed from the first child");
  assert.match(run.textContent, /line 519/);
  assert.doesNotMatch(run.textContent, /first/);
});

// The panel rendering before streamed appends became incremental, kept as the oracle: every append
// recounted the capped history and rebuilt every group, run and toggle from it.
function referenceDiagnostics(document) {
  const CLASSES = { source: "Source", compiler: "Compiler", guest: "Guest", blender: "Blender" };
  const FOLDS = { benign: "Benign Blender startup notices", linker: "Linker command" };
  const MAX = 48 * 1024;
  const container = new Element("#reference", document);
  let entries = [];
  let renderedFolds = [];
  return {
    container,
    get length() { return entries.reduce((sum, entry) => sum + entry.text.length, entries.length - 1); },
    get entries() { return entries; },
    append(kind, text, fold) {
      entries.push({ kind, text, fold });
      let length = entries.reduce((sum, entry) => sum + entry.text.length, entries.length - 1);
      while (length > MAX && entries.length > 1) length -= entries.shift().text.length + 1;
      if (length > MAX) entries[0].text = entries[0].text.slice(-MAX);
      const openEntries = new Set(renderedFolds.filter(item => item.element.open).flatMap(item => item.entries));
      renderedFolds = [];
      const groups = new Map();
      for (const entry of entries) {
        if (!groups.has(entry.kind)) groups.set(entry.kind, []);
        groups.get(entry.kind).push(entry);
      }
      const nodes = [];
      for (const [groupKind, members] of groups) {
        const group = new Element("details", document);
        group.open = true;
        const summary = new Element("summary", document);
        summary.textContent = `${CLASSES[groupKind]} · ${members.length}\n`;
        group.append(summary);
        for (let start = 0; start < members.length;) {
          const runFold = members[start].fold;
          let end = start + 1;
          while (end < members.length && members[end].fold === runFold) end += 1;
          const content = new Element("pre", document);
          for (const entry of members.slice(start, end)) content.append(document.createTextNode(`${entry.text}\n`));
          if (runFold) {
            const toggle = new Element("details", document);
            toggle.className = "diagnostic-fold";
            const run = members.slice(start, end);
            toggle.open = run.some(entry => openEntries.has(entry));
            const label = new Element("summary", document);
            label.textContent = `${FOLDS[runFold]} · ${end - start}\n`;
            toggle.append(label, content);
            group.append(toggle);
            renderedFolds.push({ element: toggle, entries: run });
          } else {
            group.append(content);
          }
          start = end;
        }
        nodes.push(group);
      }
      container.replaceChildren(...nodes);
    },
  };
}

function diagnosticTree(node) {
  return {
    tag: node.tagName, className: node.className ?? null, open: node.open ?? null,
    text: node.children.length ? null : node.textContent, children: node.children.map(diagnosticTree),
  };
}

function mulberry32(seed) {
  return () => {
    seed = (seed + 0x6d2b79f5) | 0;
    let value = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    value = (value + Math.imul(value ^ (value >>> 7), 61 | value)) ^ value;
    return ((value ^ (value >>> 14)) >>> 0) / 4294967296;
  };
}

test("incremental diagnostics match a full re-render for a chunked stream with cap overflow and group transitions", async () => {
  let output;
  let failure = null;
  const coverage = { evictions: 0, reorders: 0, folds: new Set(), groupsRemoved: 0, maxEntries: 0, userActions: 0 };
  const { document, app } = await setup({ compile: async (source, options) => {
    try {
      const gui = globalThis.__lastGui;
      const reference = referenceDiagnostics(document);
      assert.equal(output.children.length, 1, "a run starts with only its source entry");
      reference.append("source", groupNamed(output, "Source").children[1].textContent.slice(0, -1), null);
      let outputClass = "compiler";
      let linkerOpen = false;
      let step = 0;
      const compare = label => {
        assert.deepEqual(output.children.map(diagnosticTree), reference.container.children.map(diagnosticTree), `${label} (step ${step})`);
        assert.equal(output.textContent, reference.container.textContent);
      };
      compare("seed");
      const order = () => output.children.map(group => group.children[0].textContent.split(" · ")[0]).join(",");
      // Chunks are built so the expected fold follows the documented classification rules.
      const emit = (sourceName, stream, text) => {
        step += 1;
        const before = reference.entries.length;
        const beforeOrder = order();
        const terminated = /[\r\n]/.test(text);
        const body = text.replace(/[\r\n]+$/, "");
        let kind, entry, fold = null;
        if (sourceName === "gui") {
          kind = "blender";
          entry = `[Blender UI ${stream}] ${body}`;
          if (body.startsWith("Add-on not loaded: ")) fold = "benign";
          gui.emitOutput({ stream, text });
        } else {
          kind = outputClass;
          entry = `[${stream}] ${body}`;
          if (kind === "compiler" && stream === "stdout") {
            if (linkerOpen || /^Linking using .*"wasm-ld"/.test(body)) {
              fold = "linker";
              linkerOpen = !terminated;
            }
          }
          options.onOutput({ stream, text });
        }
        const beforeKinds = new Set(reference.entries.map(item => item.kind));
        reference.append(kind, entry, fold);
        if (fold) coverage.folds.add(fold);
        const evicted = before + 1 - reference.entries.length;
        coverage.evictions += evicted;
        const afterKinds = new Set(reference.entries.map(item => item.kind));
        coverage.groupsRemoved += [...beforeKinds].filter(item => !afterKinds.has(item)).length;
        coverage.maxEntries = Math.max(coverage.maxEntries, reference.entries.length);
        compare(`${sourceName} ${stream} ${JSON.stringify(text.slice(0, 40))}`);
        if (evicted > 0 && beforeOrder !== order() && beforeKinds.size === afterKinds.size && beforeKinds.has(kind)) coverage.reorders += 1;
      };
      const pad = length => "x".repeat(length);
      const folds = () => output.children.flatMap((group, groupIndex) => group.children
        .map((child, childIndex) => [child, groupIndex, childIndex]).filter(([child]) => child.className === "diagnostic-fold"));
      const toggleFold = (groupIndex, childIndex, open) => {
        output.children[groupIndex].children[childIndex].open = open;
        reference.container.children[groupIndex].children[childIndex].open = open;
        coverage.userActions += 1;
      };

      // Scripted: the user opens a linker fold, then one continuation evicts both of the fold's
      // earlier entries; a full re-render would show the remaining continuation in a closed toggle.
      emit("compiler", "stdout", 'Linking using "wasm-ld" "a"');
      emit("compiler", "stdout", '"b"');
      const [[, groupIndex, childIndex]] = folds();
      toggleFold(groupIndex, childIndex, true);
      const [sourceEntry, first, second] = reference.entries.map(item => item.text.length);
      const prefix = "[Blender UI stdout] ".length;
      while (reference.length + 1 + prefix + 3000 < 48 * 1024 - 200) emit("gui", "stdout", `${pad(3000)}\n`);
      emit("gui", "stdout", `${pad(48 * 1024 - reference.length - 1 - prefix)}\n`);
      assert.equal(reference.length, 48 * 1024);
      emit("compiler", "stdout", pad(sourceEntry + first + second + 2 - "[stdout] ".length));
      const compiler = groupNamed(output, "Compiler");
      assert.equal(compiler.children[1].children[0].textContent, "Linker command · 1\n");
      assert.equal(compiler.children[1].open, false, "a toggle whose opened entries were all evicted renders closed");
      assert.equal(order(), "Blender,Compiler", "evicting a group's first entries moves the group");

      // Randomized: interleaved compiler, guest and editor chunks with user toggles and collapses.
      const random = mulberry32(0x5eed66);
      const size = () => (random() < 0.04 ? 1000 + Math.floor(random() * 2900) : Math.floor(random() * 80));
      for (let index = 0; index < 1500; index++) {
        if (index === 800) {
          options.onStatus("Running compiled Rust guest");
          outputClass = "guest";
        }
        const roll = random();
        const end = random() < 0.5 ? "\n" : "";
        if (roll < 0.06) {
          const candidates = folds();
          if (candidates.length) {
            const [element, groupAt, childAt] = candidates[Math.floor(random() * candidates.length)];
            toggleFold(groupAt, childAt, !element.open);
          }
        } else if (roll < 0.08 && output.children.length) {
          const groupAt = Math.floor(random() * output.children.length);
          output.children[groupAt].open = false;
          reference.container.children[groupAt].open = false;
          coverage.userActions += 1;
        } else if (roll < 0.18) emit("compiler", "stdout", `Linking using "wasm-ld" "${pad(size())}"${end}`);
        else if (roll < 0.38) emit("compiler", "stdout", `"${pad(size())}"${end}`);
        else if (roll < 0.48) emit("compiler", "stdout", `plain ${pad(size())}${end}`);
        else if (roll < 0.58) emit("compiler", "stderr", `note ${pad(size())}${end}`);
        else if (roll < 0.78) emit("gui", random() < 0.5 ? "stdout" : "stderr", `Add-on not loaded: "${pad(size())}"${end}`);
        else emit("gui", "stdout", `Blender says ${pad(size())}${end}`);
      }
    } catch (error) {
      failure = error;
    }
    return compiledResult();
  } });
  output = document.querySelector("#diagnostics");
  await app.startBlender();
  app.setPreviewMode("glb");
  await app.run();
  if (failure) throw failure;
  assert.deepEqual([...coverage.folds].sort(), ["benign", "linker"]);
  assert.ok(coverage.evictions > 500, `evictions: ${coverage.evictions}`);
  assert.ok(coverage.reorders > 20, `group reorders: ${coverage.reorders}`);
  assert.ok(coverage.groupsRemoved >= 2, `groups removed: ${coverage.groupsRemoved}`);
  assert.ok(coverage.maxEntries > 300, `peak entries: ${coverage.maxEntries}`);
  assert.ok(coverage.userActions > 50, `user actions: ${coverage.userActions}`);
});

test("the introduction stays concise while language, preview, and run metrics controls remain", async () => {
  const html = await readFile(new URL("../site/index.html", import.meta.url), "utf8");
  const intro = html.match(/<section class="intro" aria-labelledby="page-title">([\s\S]*?)<\/section>/)?.[1];
  assert.ok(intro, "intro section");
  assert.match(intro, /<h1 id="page-title">[^<]+<\/h1>/);
  assert.match(intro, /<p class="lede">[^<]+<\/p>/);
  assert.match(intro, /<p class="lede">Choose an example to run\.<\/p>/);
  assert.doesNotMatch(intro, /class="pipeline"|class="eyebrow"/);
  assert.match(html, /<select id="language-select"[^>]*>[\s\S]*value="rust"[\s\S]*value="python"/);
  assert.match(html, /<label for="language-select">Language<\/label>/);
  assert.match(html, /aria-describedby="editor-help"/);
  assert.match(html, /id="editor-help"[^>]*>[\s\S]*<kbd>Ctrl<\/kbd>[\s\S]*<kbd>Enter<\/kbd>/);
  assert.match(html, /<button type="button" id="mode-blender"[^>]*>Blender editor<\/button>/);
  assert.match(html, /<button type="button" id="mode-glb"[^>]*>GLB preview<\/button>/);
  assert.match(html, /Runs need cross-origin isolation; the Blender editor also needs WebGPU/i);
  assert.match(html, /id="mode-help"[^>]*>Checking Blender support\. GLB preview is ready\.<\/span>/);
  assert.match(html, /Source limit: 256 KiB[\s\S]*six primitive types[\s\S]*up to 64 objects/);
  assert.match(html, /Run trusted Python only[\s\S]*cannot be rolled back[\s\S]*Stopping Python closes Blender/);
  assert.match(html, /Snapshots include generated objects only[\s\S]*fresh Blender instance/);
  const metrics = html.match(/<dl class="run-metrics"[^>]*>([\s\S]*?)<\/dl>/)?.[1];
  assert.deepEqual([...metrics.matchAll(/<dd id="([^"]+)">—<\/dd>/g)].map(match => match[1]),
    ["metric-compile", "metric-guest", "metric-blender", "metric-preview", "metric-wasm", "metric-commands", "metric-glb"]);
});

test("toolbar mode hides inactive controls while retaining nodes and availability", async () => {
  const { document, app } = await setup();
  const camera = ["orbit-left", "orbit-right", "zoom-in", "zoom-out", "pan-left", "pan-right", "preview-reset"].map(id => document.querySelector(`#${id}`));
  const blender = ["start-blender", "snapshot-glb", "clear-generated", "close-blender", "fullscreen-blender"].map(id => document.querySelector(`#${id}`));
  for (const cell of camera) assert.equal(cell.hidden, true);
  for (const cell of blender) assert.equal(cell.hidden, false);
  app.setPreviewMode("glb");
  for (const cell of camera) assert.equal(cell.hidden, false);
  for (const cell of blender) assert.equal(cell.hidden, true);
  await app.run();
  const download = document.querySelector("#download-scene");
  assert.equal(download.hidden, false);
  assert.equal(download.disabled, false);
  app.setPreviewMode("blender");
  assert.equal(download.hidden, false, "GLB remains downloadable from Blender mode");
  for (const cell of camera) assert.equal(cell.hidden, true);
});


test("highlight follows programmatic draft loads, language changes, input and scrolling", async () => {
  const { document, app } = await setup();
  const editor = document.querySelector("#source-editor");
  const overlay = document.querySelector("#source-highlight");
  const assertSource = () => assert.equal(overlay.textContent, editor.value + (editor.value.endsWith("\n") ? " " : ""));
  assertSource();
  const example = document.querySelector("#example-select");
  example.value = "two";
  example.dispatch("change");
  assertSource();
  const language = document.querySelector("#language-select");
  language.value = "python";
  language.dispatch("change");
  assertSource();
  assert.ok(overlay.children.some(node => node.className === "syntax-keyword"));
  editor.value = "# draft\n\tprint(42)\n";
  editor.dispatch("input");
  assertSource();
  editor.scrollTop = 100;
  editor.scrollLeft = 200;
  editor.dispatch("scroll");
  assert.equal(overlay.scrollTop, 100);
  assert.equal(overlay.scrollLeft, 200);
  document.querySelector("#reset-button").click();
  assertSource();
  assert.ok(!overlay.textContent.includes("# draft"));
  app.setPreviewMode("glb");
});
