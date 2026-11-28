import { renderSourceHighlight } from "./syntax-highlight.js?blr_app=0d1793661b4080940d2dc6982dad267747212864dd9a78ada4774d884568cff5";

// BEGIN GENERATED: protocol limits from web/protocol/spec.json (web/build/protocol-limits.mjs)
const MAX_COMMAND_BYTES = 262_144;
// END GENERATED: protocol limits
const MAX_SOURCE_BYTES = 256 * 1024;
const MAX_DRAFT_FILE_BYTES = 6 * MAX_SOURCE_BYTES + 2048;
const MAX_GUTTER_LINES = 5000;
const MAX_DIAGNOSTIC_CHARS = 48 * 1024;
const MAX_GUEST_MEMORY_BYTES = 256 * 1024 * 1024;
const SUPPORTED_WASI_IMPORTS = new Set([
  "args_get", "args_sizes_get", "clock_res_get", "clock_time_get",
  "environ_get", "environ_sizes_get", "fd_close", "fd_fdstat_get",
  "fd_fdstat_set_flags", "fd_fdstat_set_rights", "fd_filestat_get",
  "fd_read", "fd_seek", "fd_sync", "fd_tell", "fd_write",
  "poll_oneoff", "proc_exit", "proc_raise", "random_get", "sched_yield",
]);
const RUST_DRAFT_PREFIX = "blr-playground-rust-draft-v2:";
const LEGACY_RUST_DRAFT_PREFIX = "blr-playground-draft-v1:";
const PYTHON_DRAFT_PREFIX = "blr-playground-python-draft-v1:";
const $ = (selector) => document.querySelector(selector);

const select = $("#example-select");
const editor = $("#source-editor");
const gutter = $("#line-numbers");
const runButton = $("#run-button");
const cancelButton = $("#cancel-button");
const resetButton = $("#reset-button");
const downloadDraftButton = $("#download-draft");
const loadDraftButton = $("#load-draft");
const draftFileInput = $("#draft-file-input");
const languageSelect = $("#language-select");
const entrypointControl = $("#entrypoint-control");
const entrypointSelect = $("#entrypoint-select");
const diagnostics = $("#diagnostics");
const phase = $("#phase");
const runPanel = $(".run-panel");
const runtimeNote = $("#runtime-note");
const viewportEmpty = $("#viewport-empty");
const viewportMessage = $("#viewport-message");
const previewBadge = $("#preview-badge");
const guiHost = $("#blender-gui-host");
const glbHost = $("#glb-preview-host");
const modeHelp = $("#mode-help");
const startBlenderButton = $("#start-blender");
const snapshotGlbButton = $("#snapshot-glb");
const clearGeneratedButton = $("#clear-generated");
const closeBlenderButton = $("#close-blender");
const fullscreenBlenderButton = $("#fullscreen-blender");
const stats = {
  objects: $("#stat-objects"),
  vertices: $("#stat-vertices"),
  triangles: $("#stat-triangles"),
  version: $("#stat-version"),
};
const stages = { compile: $("#stage-compile"), blender: $("#stage-blender"), preview: $("#stage-preview") };
let compileRust;
let runBlenderScene;
let runPythonScene;
let createScenePreview;
let createBlenderGui;
let checkBlenderCapability;
let preview;
let blenderGui;
let guiEnsurePromise = null;
let guiStartupInProgress = false;

let examples = [];
let activeExample = null;
let activeLanguage = "rust";
let activeRustEntryPoint = "scene";
let exampleInputs = null;
let previewModeExplicitlySelected = false;
let activeRun = null;
let runSerial = 0;
let draftTimer = 0;
let draftLoadInProgress = false;
const draftMemory = new Map();
const protectedMalformedRustDrafts = new Set();
let ready = false;
let previewMode = "glb";
let guiAvailable = false;
let guiCapabilitySupported = false;
let guiCapabilityReason = "Checking whether this browser can run the Blender editor…";
let guiFailure = "";
let guiFatal = false;
let guiDocumentInvalidated = false;
let guiSnapshotPreviousDocument = false;
let guiFrameVisible = false;
let guiFrameWaiter = null;
let guiPendingCreateRequestId = null;
let guiCanceledCreateRequestId = null;
let guiLeaseToken = null;
let guiIdentity = null;
let guiScenePresent = false;
let guiSummary = null;
let guiSnapshotPresent = false;
let guiSnapshotFresh = false;
let guiSnapshotGeneration = 0;
let glbIdentity = null;
let glbSummary = null;
let currentPreview = false;
let hasRunResult = false;
let lastGuestBoundaryProof = null;
let progressGeneration = 0;
let progressRecords = new Map();
let setupProgressGeneration = 0;

const progressContainer = $("#loading-progress");
const progressBar = $("#loading-progress-bar");
const progressLabel = $("#loading-progress-label");
const progressAmount = $("#loading-progress-amount");

function setPhase(label, state = "idle") {
  phase.textContent = label;
  phase.dataset.state = state;
}

// Classes are explicit at emission, independent of the contents of untrusted output.
const DIAGNOSTIC_CLASSES = {
  source: "Source", compiler: "Compiler", guest: "Guest", python: "Python",
  blender: "Blender", preview: "Preview", error: "Errors", cancel: "Cancellation", fallback: "Fallback",
};
// Folding hides known noise behind a closed, counted toggle inside its class group. It is decided
// once per entry, at emission, and only for streamed output chunks of two classes:
// - benign: a Blender-class chunk ("[stdout] ", "[stderr] ", "[Blender UI stdout] " or
//   "[Blender UI stderr] ") in which every non-empty line is one of the known headless-startup
//   notices below, each anchored at the start of its line;
// - linker: a Compiler-class "[stdout] " chunk that starts "Linking using " and names "wasm-ld"
//   opens the linker command. Later Compiler-class "[stdout] " chunks continue it while that
//   stdout line is unterminated; the chunk carrying its newline is the last continuation. A chunk
//   with text after that newline is not folded and ends the command, as does any non-stream
//   Compiler entry (such as "[compile] ..."); stderr chunks are a separate stream, leave it open
//   and are never folded themselves.
// Nothing else folds: no Source, Guest (including [guest boundary] and its summary), Python,
// Preview, Errors, Cancellation or Fallback entry, no [compile] line, no non-stream output, and no
// chunk with a line starting with a compiler-style "error:", "error[...]:", "warning:" or
// "aborting due to", or containing "[error]". Consecutive entries with the same fold share one
// toggle, so folding never reorders a group. Every entry's full text stays in the panel's
// textContent; toggle summaries, like group headers, are outside the history cap.
const DIAGNOSTIC_FOLDS = { benign: "Benign Blender startup notices", linker: "Linker command" };
const BENIGN_BLENDER_NOTICES = [
  /^Add-on not loaded: /,
  /^Freestyle: couldn't find /,
  /^(?:Internal error: )?\S*addons_core was not found!?$/,
  /^Unable to find the Python binary\b/,
  /^blf_load_font_default: 'fonts' data path not found\b/,
  /^Font data directory "fonts\/" could not be detected!?$/,
];
const BLENDER_STREAM_PREFIX = /^\[(?:Blender UI )?(?:stdout|stderr)\] /;
const NEVER_FOLD = /^\s*(?:(?:error|warning)(?:\[[A-Za-z0-9_-]+\])?:|aborting due to )/m;
// The panel is updated in place. Entries are queued oldest first from `diagnosticHead`. A group
// lists its runs, maximal sequences of consecutive entries in that group with the same fold, and
// links its entries through `next`; each run's <pre> contains one text node per entry. The cap
// evicts the oldest entry, which is always the first child of its group's first run.
let diagnosticEntries = [];
let diagnosticHead = 0;
let diagnosticChars = 0;
let diagnosticSerial = 0;
let diagnosticGroups = new Map();
let diagnosticGroupOrder = [];
let linkerCommandOpen = false;

function diagnosticFold(kind, text, stream) {
  const neverFolds = message => NEVER_FOLD.test(message) || text.includes("[error]");
  if (kind === "blender" && stream) {
    const message = text.replace(BLENDER_STREAM_PREFIX, "");
    if (message === text || neverFolds(message)) return null;
    const lines = message.split(/\r?\n/).filter(line => line.trim());
    return lines.length > 0 && lines.every(line => BENIGN_BLENDER_NOTICES.some(notice => notice.test(line))) ? "benign" : null;
  }
  if (kind !== "compiler") return null;
  if (!stream) {
    linkerCommandOpen = false;
    return null;
  }
  if (!text.startsWith("[stdout] ")) return null;
  const message = text.slice("[stdout] ".length);
  const continues = linkerCommandOpen || /^Linking using .*"wasm-ld"/.test(message);
  if (!continues || /[\r\n]/.test(message) || neverFolds(message)) {
    linkerCommandOpen = false;
    return null;
  }
  linkerCommandOpen = !stream.terminated;
  return "linker";
}

function clearDiagnostics() {
  diagnosticEntries = [];
  diagnosticHead = 0;
  diagnosticChars = 0;
  diagnosticGroups = new Map();
  diagnosticGroupOrder = [];
  linkerCommandOpen = false;
  diagnostics.replaceChildren();
}

function diagnosticSummary(group) {
  return `${DIAGNOSTIC_CLASSES[group.kind]} · ${group.count}\n`;
}

function diagnosticFoldLabel(run) {
  return `${DIAGNOSTIC_FOLDS[run.fold]} · ${run.count}\n`;
}

// Removes the oldest entry and reports whether its group must move later: groups appear in the
// order of their oldest remaining entry.
function evictOldestDiagnostic(dirty) {
  const entry = diagnosticEntries[diagnosticHead];
  diagnosticEntries[diagnosticHead] = undefined;
  diagnosticHead += 1;
  if (diagnosticHead >= 1024 && diagnosticHead * 2 >= diagnosticEntries.length) {
    diagnosticEntries.splice(0, diagnosticHead);
    diagnosticHead = 0;
  }
  diagnosticChars -= entry.text.length + 1;
  const group = diagnosticGroups.get(entry.kind);
  const run = entry.run;
  run.count -= 1;
  group.count -= 1;
  group.first = entry.next;
  if (run.count === 0) {
    run.element.remove();
    group.runHead += 1;
    if (group.runHead >= 64 && group.runHead * 2 >= group.runs.length) {
      group.runs.splice(0, group.runHead);
      group.runHead = 0;
    }
  } else {
    run.content.firstChild?.remove();
    dirty.runs.add(run);
  }
  if (group.count === 0) {
    group.element.remove();
    diagnosticGroups.delete(entry.kind);
    diagnosticGroupOrder.splice(diagnosticGroupOrder.indexOf(group), 1);
    return false;
  }
  dirty.groups.add(group);
  const index = diagnosticGroupOrder.indexOf(group);
  let target = index;
  while (target + 1 < diagnosticGroupOrder.length && diagnosticGroupOrder[target + 1].first.serial < group.first.serial) target += 1;
  if (target === index) return false;
  diagnosticGroupOrder.splice(index, 1);
  diagnosticGroupOrder.splice(target, 0, group);
  return true;
}

// `stream` is set only for streamed output chunks; `terminated` reports whether the raw chunk
// contained a newline, which the stripped entry text no longer shows.
function appendDiagnostic(kind, text, stream = null) {
  if (typeof text !== "string" || text.length === 0) return;
  const entry = { kind, text, fold: diagnosticFold(kind, text, stream), serial: diagnosticSerial++, run: null, next: null };
  // The cap counts the new entry, but older entries leave before it joins the panel, so a toggle
  // whose earlier entries are all evicted is replaced by a new, closed one.
  const dirty = { runs: new Set(), groups: new Set() };
  let reordered = false;
  diagnosticChars += text.length + 1;
  while (diagnosticChars - 1 > MAX_DIAGNOSTIC_CHARS && diagnosticHead < diagnosticEntries.length) {
    if (evictOldestDiagnostic(dirty)) reordered = true;
  }
  if (diagnosticChars - 1 > MAX_DIAGNOSTIC_CHARS) {
    entry.text = entry.text.slice(-MAX_DIAGNOSTIC_CHARS);
    diagnosticChars = entry.text.length + 1;
  }
  let group = diagnosticGroups.get(kind);
  if (!group) {
    const element = document.createElement("details");
    element.open = true;
    const summary = document.createElement("summary");
    element.append(summary);
    group = { kind, element, summary, runs: [], runHead: 0, count: 0, first: null, last: null };
    diagnosticGroups.set(kind, group);
    diagnosticGroupOrder.push(group);
    diagnostics.append(element);
  }
  let run = group.runs.length > group.runHead ? group.runs[group.runs.length - 1] : null;
  if (!run || run.fold !== entry.fold) {
    const content = document.createElement("pre");
    run = { fold: entry.fold, element: content, content, label: null, count: 0 };
    if (entry.fold) {
      const toggle = document.createElement("details");
      toggle.className = "diagnostic-fold";
      toggle.open = false;
      const label = document.createElement("summary");
      toggle.append(label, content);
      run.element = toggle;
      run.label = label;
    }
    group.runs.push(run);
    group.element.append(run.element);
  }
  run.count += 1;
  run.content.append(document.createTextNode(`${entry.text}\n`));
  entry.run = run;
  if (group.last) group.last.next = entry;
  else group.first = entry;
  group.last = entry;
  group.count += 1;
  diagnosticEntries.push(entry);
  dirty.runs.add(run);
  dirty.groups.add(group);
  for (const changed of dirty.runs) {
    if (changed.count === 0) continue;
    if (changed.label) changed.label.textContent = diagnosticFoldLabel(changed);
  }
  for (const changed of dirty.groups) {
    if (changed.count > 0) changed.summary.textContent = diagnosticSummary(changed);
  }
  if (reordered) diagnostics.replaceChildren(...diagnosticGroupOrder.map(item => item.element));
  // New output reopens every group, including one the user collapsed; a fold toggle keeps the
  // state the user gave it for as long as any of its entries remains.
  for (const item of diagnosticGroupOrder) if (!item.element.open) item.element.open = true;
  diagnostics.scrollTop = diagnostics.scrollHeight;
}

const metricCells = {
  compile: $("#metric-compile"), guest: $("#metric-guest"),
  blender: $("#metric-blender"), preview: $("#metric-preview"),
};
// Byte sizes the run itself produced: the compiled guest module, the validated scene-command
// JSON sent to Blender (UTF-8) and the preview GLB. Python runs produce neither of the first two.
const sizeCells = { wasm: $("#metric-wasm"), commands: $("#metric-commands"), glb: $("#metric-glb") };
function formatBytes(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  const kib = (bytes / 1024).toFixed(1);
  return Number(kib) < 1024 ? `${kib} KiB` : `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
}
function renderMetrics(run) {
  if (activeRun !== run) return;
  for (const [name, cell] of Object.entries(metricCells)) {
    const duration = run.metrics[name];
    cell.textContent = duration === null ? "—" : `${(duration / 1000).toFixed(2)} s`;
  }
  for (const [name, cell] of Object.entries(sizeCells)) {
    const bytes = run.sizes[name];
    cell.textContent = bytes === null ? "—" : formatBytes(bytes);
  }
}
function recordSize(run, name, bytes) {
  if (activeRun !== run || !Number.isSafeInteger(bytes) || bytes < 0) return;
  run.sizes[name] = bytes;
  renderMetrics(run);
}
function startMetric(run, name) {
  if (activeRun !== run || run.metricStarts[name] !== undefined) return;
  run.metricStarts[name] = performance.now();
}
function endMetric(run, name) {
  if (activeRun !== run || run.metricStarts[name] === undefined) return;
  run.metrics[name] = (run.metrics[name] ?? 0) + performance.now() - run.metricStarts[name];
  delete run.metricStarts[name];
  renderMetrics(run);
}
function freezeMetrics(run) {
  for (const name of Object.keys(run.metricStarts)) endMetric(run, name);
  renderMetrics(run);
}

function appendPythonDiagnostics(result) {
  for (const [field, label] of [["stdout", "python stdout"], ["stderr", "python stderr"], ["traceback", "python traceback"]]) {
    const output = result?.[field];
    if (typeof output !== "string" || output.length === 0) continue;
    const clipped = output.length > 12000 ? `${output.slice(0, 12000)} … [output truncated]` : output;
    appendDiagnostic("python", `[${label}] ${clipped}`);
  }
}

function setStage(name, state, detail) {
  const element = stages[name];
  if (!element) return;
  element.dataset.state = state;
  if (detail) element.setAttribute("aria-label", `${element.textContent.trim()}: ${detail}`);
  else element.removeAttribute("aria-label");
}

function resetStages() {
  for (const name of Object.keys(stages)) setStage(name, "idle");
}

const PROGRESS_PHASE_LABELS = {
  fetch: "Downloading compiler inputs",
  verify: "Verifying downloaded inputs",
  decode: "Decoding compiler inputs",
  unpack: "Unpacking Rust standard library",
  initialize: "Starting runtime assets",
  compile: "Compiling source",
  execute: "Running source",
};

function beginProgress(label) {
  const generation = ++progressGeneration;
  progressRecords = new Map();
  progressContainer.hidden = false;
  progressBar.removeAttribute("value");
  progressBar.setAttribute("aria-valuetext", label);
  progressLabel.textContent = label;
  progressAmount.textContent = "";
  return generation;
}

function progressBytes(value) {
  if (!Number.isFinite(value) || value < 0) return "—";
  const mib = value / (1024 * 1024);
  return `${mib.toFixed(mib < 10 ? 1 : 0)} MiB`;
}

function reportProgress(generation, record) {
  if (generation !== progressGeneration || !record || typeof record !== "object") return;
  const { phase: progressPhase, asset, state } = record;
  const label = PROGRESS_PHASE_LABELS[progressPhase];
  if (!label || !["start", "update", "complete", "error", "cancelled"].includes(state)) return;
  const key = `${progressPhase}:${typeof asset === "string" ? asset : "work"}`;
  progressRecords.set(key, record);
  const phaseRecords = [...progressRecords.values()].filter(item => item.phase === progressPhase);
  const measurable = phaseRecords.filter(item => Number.isFinite(item.loadedBytes) && item.loadedBytes >= 0);
  const totalKnown = measurable.length > 0 && measurable.every(item => Number.isFinite(item.totalBytes) && item.totalBytes > 0);
  let detail = "";
  if (progressPhase === "fetch" && measurable.length > 0) {
    const loaded = measurable.reduce((sum, item) => sum + item.loadedBytes, 0);
    const total = measurable.reduce((sum, item) => sum + (item.totalBytes ?? 0), 0);
    detail = totalKnown ? `${progressBytes(loaded)} of ${progressBytes(total)}` : `${progressBytes(loaded)} downloaded; total size unknown`;
    if (totalKnown && total > 0) {
      const percent = Math.min(100, Math.round(loaded / total * 100));
      progressBar.value = percent;
      progressBar.setAttribute("value", String(percent));
    }
    else progressBar.removeAttribute("value");
  } else if (progressPhase === "verify" && measurable.length > 0) {
    detail = `${progressBytes(measurable.reduce((sum, item) => sum + item.loadedBytes, 0))} checked`;
    progressBar.removeAttribute("value");
  } else {
    progressBar.removeAttribute("value");
  }
  const errors = phaseRecords.filter(item => item.state === "error" && typeof item.error === "string");
  const completeCount = phaseRecords.filter(item => item.state === "complete").length;
  const memoryCachedCount = phaseRecords.filter(item => item.state === "complete" && item.source === "memory-cache").length;
  const currentAssets = phaseRecords.filter(item => !["complete", "error", "cancelled"].includes(item.state)).length;
  const status = errors.length ? errors[0].error : currentAssets ? "" : completeCount ? "Complete" : "";
  const cacheDetail = memoryCachedCount ? `${memoryCachedCount} input${memoryCachedCount === 1 ? "" : "s"} reused from memory` : "";
  const amount = [detail, cacheDetail, status].filter(Boolean).join(" · ");
  progressLabel.textContent = label;
  progressAmount.textContent = amount;
  progressBar.setAttribute("aria-valuetext", [label, amount].filter(Boolean).join(": "));
  setPhase(label, "running");
}

function clearProgress(generation) {
  if (generation !== progressGeneration) return;
  progressGeneration += 1;
  progressContainer.hidden = true;
  progressBar.removeAttribute("value");
  progressBar.removeAttribute("aria-valuetext");
  progressLabel.textContent = "";
  progressAmount.textContent = "";
  progressRecords = new Map();
}

function setRunButton(label, disabled = false) {
  runButton.disabled = disabled;
  runButton.querySelector("span:last-child").textContent = label;
}

function sourceWithinLimit(source) {
  return new TextEncoder().encode(source).byteLength <= MAX_SOURCE_BYTES;
}

function refreshHighlight() {
  const highlight = $("#source-highlight");
  if (sourceWithinLimit(editor.value)) renderSourceHighlight(highlight, editor.value, activeLanguage);
  else highlight.textContent = editor.value;
  if (Number.isFinite(editor.clientWidth)) highlight.style.width = `${editor.clientWidth}px`;
  if (Number.isFinite(editor.clientHeight)) highlight.style.height = `${editor.clientHeight}px`;
  highlight.scrollTop = editor.scrollTop;
  highlight.scrollLeft = editor.scrollLeft;
}
function updateGutter() {
  refreshHighlight();
  if (!sourceWithinLimit(editor.value)) {
    gutter.textContent = "…";
    gutter.scrollTop = editor.scrollTop;
    return;
  }
  let count = 1;
  for (const character of editor.value) if (character === "\n") count += 1;
  const shown = Math.min(count, MAX_GUTTER_LINES);
  gutter.textContent = Array.from({ length: shown }, (_, index) => String(index + 1)).join("\n");
  if (count > MAX_GUTTER_LINES) gutter.textContent += `\n… (${count} lines)`;
  gutter.scrollTop = editor.scrollTop;
}

function draftKey(id, language = activeLanguage) {
  return `${language === "python" ? PYTHON_DRAFT_PREFIX : RUST_DRAFT_PREFIX}${id}`;
}

function legacyRustDraftKey(id) {
  return `${LEGACY_RUST_DRAFT_PREFIX}${id}`;
}

function validRustDraft(value) {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const keys = Object.keys(value).sort();
  return keys.length === 3 && keys[0] === "entryPoint" && keys[1] === "schema" && keys[2] === "source"
    && value.schema === "blr-rust-draft-v2"
    && typeof value.source === "string"
    && (value.entryPoint === "scene" || value.entryPoint === "main");
}

function rustDraftRecord(source, entryPoint = activeRustEntryPoint) {
  return { schema: "blr-rust-draft-v2", source, entryPoint };
}

function rememberDraft(key, draft) {
  draftMemory.set(key, draft);
  if (key === draftKey(activeExample?.id, "rust")) activeRustEntryPoint = draft.entryPoint;
}

function loadRustDraft(example) {
  const key = draftKey(example.id, "rust");
  const inTab = draftMemory.get(key);
  if (inTab) {
    activeRustEntryPoint = inTab.entryPoint;
    return inTab.source;
  }
  try {
    const stored = localStorage.getItem(key);
    if (stored !== null) {
      let parsed;
      try { parsed = JSON.parse(stored); } catch {}
      if (validRustDraft(parsed)) {
        rememberDraft(key, parsed);
        return parsed.source;
      }
      protectedMalformedRustDrafts.add(key);
    }
    const legacy = localStorage.getItem(legacyRustDraftKey(example.id));
    if (legacy !== null) {
      const migrated = rustDraftRecord(legacy, "main");
      rememberDraft(key, migrated);
      if (!protectedMalformedRustDrafts.has(key)) {
        try { localStorage.setItem(key, JSON.stringify(migrated)); } catch {}
      }
      return legacy;
    }
  } catch {
    // The tab cache below keeps edits and entrypoint choices available if storage fails.
  }
  activeRustEntryPoint = example.rustEntryPoint;
  return example.source;
}

function saveDraft() {
  if (!activeExample) return;
  const key = draftKey(activeExample.id, activeLanguage);
  if (activeLanguage === "rust") rememberDraft(key, rustDraftRecord(editor.value));
  else draftMemory.set(key, editor.value);
  try {
    if (activeLanguage === "rust") {
      if (protectedMalformedRustDrafts.has(key)) {
        $("#draft-status").textContent = "Saved Rust draft is malformed; changes stay in this tab until reset";
        return;
      }
      localStorage.setItem(key, JSON.stringify(rustDraftRecord(editor.value)));
    } else {
      localStorage.setItem(key, editor.value);
    }
    $("#draft-status").textContent = "Draft saved in this browser";
  } catch {
    $("#draft-status").textContent = "Draft stays in this tab (browser storage unavailable)";
  }
}

function updateDraftActionControls() {
  downloadDraftButton.disabled = !activeExample || !sourceWithinLimit(editor.value);
  loadDraftButton.disabled = !activeExample || Boolean(activeRun) || draftLoadInProgress;
}

function downloadDraft() {
  if (!activeExample || !sourceWithinLimit(editor.value)) return;
  const record = activeLanguage === "rust"
    ? { schema: "blr-playground-draft-v1", exampleId: activeExample.id, language: "rust", source: editor.value, entryPoint: activeRustEntryPoint }
    : { schema: "blr-playground-draft-v1", exampleId: activeExample.id, language: "python", source: editor.value };
  const blob = new Blob([`${JSON.stringify(record, null, 2)}\n`], { type: "application/json" });
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = `blr-${activeExample.id}-${activeLanguage}.json`;
  link.click();
  window.setTimeout(() => URL.revokeObjectURL(url), 0);
  $("#draft-status").textContent = "Draft downloaded";
}

function validatePortableDraft(value) {
  if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error("Draft file must contain a JSON object.");
  const rust = value.language === "rust";
  const keys = Object.keys(value).sort();
  const expected = rust
    ? ["entryPoint", "exampleId", "language", "schema", "source"]
    : ["exampleId", "language", "schema", "source"];
  if (keys.length !== expected.length || keys.some((key, index) => key !== expected[index])) throw new Error("Draft file has unexpected or missing fields.");
  if (value.schema !== "blr-playground-draft-v1" || typeof value.exampleId !== "string" || typeof value.source !== "string" || !sourceWithinLimit(value.source)) {
    throw new Error("Draft file schema or source size is invalid (source limit: 256 KiB UTF-8).");
  }
  const example = examples.find(item => item.id === value.exampleId);
  if (!example) throw new Error("Draft file names an unknown example.");
  const languages = Array.isArray(example.languages) ? example.languages : ["rust", ...(typeof example.pythonSource === "string" ? ["python"] : [])];
  if (!languages.includes(value.language) || (value.language === "python" && typeof example.pythonSource !== "string")) throw new Error("Draft language is not supported by this example.");
  if (rust && value.entryPoint !== "scene" && value.entryPoint !== "main") throw new Error("Rust draft entrypoint must be scene or main.");
  if (!rust && value.language !== "python") throw new Error("Draft language must be rust or python.");
  return { example, language: value.language, source: value.source, entryPoint: rust ? value.entryPoint : null };
}

function existingTargetDraft(example, language) {
  if (activeExample?.id === example.id && activeLanguage === language) {
    return { source: editor.value, entryPoint: language === "rust" ? activeRustEntryPoint : null, malformed: false };
  }
  const key = draftKey(example.id, language);
  if (draftMemory.has(key)) {
    const draft = draftMemory.get(key);
    return language === "rust" ? { source: draft.source, entryPoint: draft.entryPoint, malformed: false } : { source: draft, entryPoint: null, malformed: false };
  }
  if (language === "rust") {
    let malformed = false;
    try {
      const raw = localStorage.getItem(key);
      if (raw !== null) {
        let parsed;
        try { parsed = JSON.parse(raw); } catch {}
        if (validRustDraft(parsed)) return { source: parsed.source, entryPoint: parsed.entryPoint, malformed: false };
        malformed = true;
      }
      const legacy = localStorage.getItem(legacyRustDraftKey(example.id));
      if (legacy !== null) return { source: legacy, entryPoint: "main", malformed };
      return { source: example.source, entryPoint: example.rustEntryPoint, malformed };
    } catch {
      return { source: example.source, entryPoint: example.rustEntryPoint, malformed, storageUnavailable: true };
    }
  }
  try {
    const raw = localStorage.getItem(key);
    return { source: raw ?? exampleSource(example, language), entryPoint: null, malformed: false };
  } catch {
    return { source: exampleSource(example, language), entryPoint: null, malformed: false, storageUnavailable: true };
  }
}

async function loadDraftFile(file) {
  if (!file || draftLoadInProgress || activeRun || !activeExample) return;
  draftLoadInProgress = true;
  updateDraftActionControls();
  const snapshot = { example: activeExample, language: activeLanguage, source: editor.value, entryPoint: activeRustEntryPoint, runSerial };
  try {
    if (!Number.isSafeInteger(file.size) || file.size < 1 || file.size > MAX_DRAFT_FILE_BYTES) throw new Error("Draft file exceeds the allowed file size.");
    const bytes = await file.arrayBuffer();
    if (bytes.byteLength > MAX_DRAFT_FILE_BYTES) throw new Error("Draft file exceeds the allowed file size.");
    const text = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
    const parsed = validatePortableDraft(JSON.parse(text));
    if (activeRun || activeExample !== snapshot.example || activeLanguage !== snapshot.language || editor.value !== snapshot.source || activeRustEntryPoint !== snapshot.entryPoint || runSerial !== snapshot.runSerial) {
      throw new Error("Draft was not loaded because the editor changed while the file was being read.");
    }
    const existing = existingTargetDraft(parsed.example, parsed.language);
    const canonical = exampleSource(parsed.example, parsed.language);
    const canonicalEntryPoint = parsed.language === "rust" ? parsed.example.rustEntryPoint : null;
    const editedTarget = existing.source !== canonical || (parsed.language === "rust" && existing.entryPoint !== canonicalEntryPoint);
    const changedTarget = existing.source !== parsed.source || (parsed.language === "rust" && existing.entryPoint !== parsed.entryPoint);
    if (editedTarget && changedTarget && !window.confirm(`Replace the edited ${parsed.language} draft for “${parsed.example.title}”?`)) {
      $("#draft-status").textContent = "Draft load canceled";
      return;
    }
    if (activeRun || activeExample !== snapshot.example || activeLanguage !== snapshot.language || editor.value !== snapshot.source || activeRustEntryPoint !== snapshot.entryPoint || runSerial !== snapshot.runSerial) {
      throw new Error("Draft was not loaded because the editor changed before confirmation completed.");
    }
    clearTimeout(draftTimer);
    saveDraft();
    const key = draftKey(parsed.example.id, parsed.language);
    let storageSaved = true;
    let preservedMalformed = false;
    if (parsed.language === "rust") {
      const record = rustDraftRecord(parsed.source, parsed.entryPoint);
      rememberDraft(key, record);
      if (existing.malformed) protectedMalformedRustDrafts.add(key);
      preservedMalformed = existing.malformed || protectedMalformedRustDrafts.has(key);
      if (preservedMalformed) {
        storageSaved = false;
      } else {
        try { localStorage.setItem(key, JSON.stringify(record)); } catch { storageSaved = false; }
      }
    } else {
      draftMemory.set(key, parsed.source);
      try { localStorage.setItem(key, parsed.source); } catch { storageSaved = false; }
    }
    activeExample = parsed.example;
    activeLanguage = parsed.language;
    select.value = parsed.example.id;
    languageSelect.value = parsed.language;
    if (parsed.language === "rust") activeRustEntryPoint = parsed.entryPoint;
    editor.value = parsed.source;
    editor.disabled = false;
    resetButton.disabled = false;
    $("#example-description").textContent = parsed.example.description;
    updateEditorLanguageLabels();
    updateGutter();
    markResultStale();
    $("#draft-status").textContent = preservedMalformed
      ? `Draft loaded in this tab · malformed saved Rust draft left unchanged · ${parsed.example.title} · ${parsed.language}`
      : storageSaved
        ? `Draft loaded · ${parsed.example.title} · ${parsed.language}`
        : `Draft loaded in this tab · browser storage unavailable · ${parsed.example.title} · ${parsed.language}`;
  } catch (error) {
    $("#draft-status").textContent = `Draft not loaded: ${errorText(error, "file is invalid")}`;
  } finally {
    draftLoadInProgress = false;
    draftFileInput.value = "";
    updateDraftActionControls();
  }
}

function exampleSource(example, language = activeLanguage) {
  return language === "python" ? example.pythonSource : example.source;
}

function loadDraft(example, language = activeLanguage) {
  if (language === "rust") return loadRustDraft(example);
  const key = draftKey(example.id, language);
  if (draftMemory.has(key)) return draftMemory.get(key);
  const source = exampleSource(example, language);
  try {
    const stored = localStorage.getItem(key);
    const draft = stored ?? source;
    draftMemory.set(key, draft);
    return draft;
  } catch {
    return source;
  }
}

function updateEditorLanguageLabels() {
  const languageName = activeLanguage === "python" ? "Python" : "Rust";
  entrypointControl.hidden = activeLanguage !== "rust";
  entrypointSelect.disabled = activeLanguage !== "rust" || !ready || Boolean(activeRun);
  entrypointSelect.value = activeRustEntryPoint;
  $("#editor-title").textContent = `${languageName} source`;
  const compileStageLabel = stages.compile.querySelector("span:last-child");
  if (compileStageLabel) compileStageLabel.textContent = activeLanguage === "python" ? "Python source" : "Rust compile";
  editor.setAttribute("aria-label", `Editable ${languageName} source`);
  updateDraftActionControls();
  $("#editor-help").innerHTML = activeLanguage === "python"
    ? "Tab inserts spaces. Python runs real <code>bpy</code> in Blender; it can change any scene object. Canceling after dispatch closes the editor to stop execution."
    : 'Choose Scene function for a scene-building function or Full program for a standalone program. Press <kbd>Ctrl</kbd>/<kbd>⌘</kbd> + <kbd>Enter</kbd> to run.';
  setRunButton(activeLanguage === "python"
    ? (previewMode === "blender" ? "Run Python in Blender" : "Run Python + Blender")
    : (previewMode === "blender" ? "Run in Blender" : "Run Rust + Blender"), !ready || Boolean(activeRun));
}

function selectLanguage(language) {
  if ((language !== "rust" && language !== "python") || !activeExample || activeRun || language === activeLanguage) return;
  const supported = Array.isArray(activeExample.languages)
    ? activeExample.languages.includes(language)
    : typeof exampleSource(activeExample, language) === "string";
  if (!supported || (language === "python" && typeof exampleSource(activeExample, "python") !== "string")) {
    languageSelect.value = activeLanguage;
    return;
  }
  saveDraft();
  activeLanguage = language;
  editor.value = loadDraft(activeExample, activeLanguage);
  updateEditorLanguageLabels();
  updateGutter();
  languageSelect.value = language;
  $("#draft-status").textContent = `Drafts saved per example and language · ${activeExample.title} · ${activeLanguage === "python" ? "Python" : "Rust"}`;
  markResultStale();
  if (activeLanguage === "python") {
    $("#language-note").textContent = "Runs real bpy in Blender and may change any scene object.";
    runtimeNote.textContent = "Python runs inside Blender with access to bpy and can change any scene object. Only objects in the generated lease are replaced or cleared by later runs and the Clear button.";
  } else {
    $("#language-note").textContent = "Rust and Python drafts are saved separately.";
  }
}

function selectExample(id) {
  if (activeRun) return;
  const example = examples.find((item) => item.id === id);
  if (!example) return;
  if (activeExample) saveDraft();
  activeExample = example;
  updateDraftActionControls();
  if (activeLanguage === "python" && typeof exampleSource(example, "python") !== "string") activeLanguage = "rust";
  if (languageSelect) languageSelect.value = activeLanguage;
  editor.value = loadDraft(example, activeLanguage);
  editor.disabled = false;
  resetButton.disabled = false;
  $("#draft-status").textContent = `Drafts saved per example and language · ${example.title} · ${activeLanguage === "python" ? "Python" : "Rust"}`;
  $("#example-description").textContent = example.description;
  updateEditorLanguageLabels();
  updateGutter();
  updateDraftActionControls();
  if (!sourceWithinLimit(editor.value)) runtimeNote.textContent = "Saved draft exceeds the 256 KiB source limit. Reduce it before running; the draft was preserved.";
  markResultStale();
}

function markResultStale() {
  if (!hasRunResult) return;
  if (previewMode === "blender" && guiScenePresent) {
    previewBadge.textContent = "Blender scene · source changed";
    runtimeNote.textContent = "The editable Blender scene is unchanged. Run again to replace the generated scene; separately created Blender objects remain.";
    return;
  }
  if (previewMode === "glb" && guiSnapshotPresent) {
    previewBadge.textContent = guiSnapshotFresh ? "GLB snapshot · current" : "GLB snapshot · stale";
    runtimeNote.textContent = "Source changed. The GLB shows the Blender scene at snapshot time; run again to preview the current source.";
    return;
  }
  previewBadge.textContent = "Previous run";
  runtimeNote.textContent = "Source changed. Geometry and stats show the previous completed run; run again to update them.";
}

function enablePreviewControls(interactive, artifact = interactive) {
  for (const id of ["orbit-left", "orbit-right", "zoom-in", "zoom-out", "pan-left", "pan-right", "preview-reset"]) {
    $(`#${id}`).disabled = !interactive;
  }
  $("#download-scene").disabled = !artifact;
  updateToolbarVisibility();
}

function summarizeIdentity(identity) {
  if (!identity || typeof identity !== "object") return "Unknown";
  const value = identity.blenderVersion ?? identity.blender_version ?? identity.version;
  return Array.isArray(value) ? value.join(".") : typeof value === "string" || typeof value === "number" ? String(value) : "Unknown";
}

function setSceneSummary(summary, identity) {
  glbSummary = summary;
  glbIdentity = identity;
  stats.objects.textContent = String(summary.objects);
  stats.vertices.textContent = String(summary.vertices);
  stats.triangles.textContent = String(summary.triangles);
  stats.version.textContent = summarizeIdentity(identity);
  currentPreview = $("#preview-host model-viewer") !== null;
  hasRunResult = true;
  enablePreviewControls(currentPreview, Boolean(preview.artifact()));
  previewBadge.textContent = currentPreview ? "Preview ready" : "Mesh ready · viewer unavailable";
  viewportEmpty.hidden = true;
}

function updateToolbarVisibility() {
  for (const id of ["start-blender", "snapshot-glb", "clear-generated", "close-blender", "fullscreen-blender"]) {
    $(`#${id}`).hidden = previewMode !== "blender";
  }
  // Without WebGPU support Blender mode cannot be selected, so its support recheck stays in GLB mode.
  if (!guiCapabilitySupported) startBlenderButton.hidden = false;
  for (const id of ["orbit-left", "orbit-right", "zoom-in", "zoom-out", "pan-left", "pan-right", "preview-reset"]) {
    $(`#${id}`).hidden = previewMode !== "glb";
  }
  $("#download-scene").hidden = previewMode === "blender" && $("#download-scene").disabled;
}
function updateGuiActions() {
  updateToolbarVisibility();
  const mounted = Boolean(blenderGui);
  const guiReady = mounted && blenderGui.ready === true && guiFrameVisible && !guiDocumentInvalidated;
  startBlenderButton.disabled = !ready || guiFatal || guiDocumentInvalidated || guiStartupInProgress || Boolean(activeRun) || guiReady || Boolean(blenderGui?.busy);
  startBlenderButton.textContent = guiReady ? "Blender initialized" : !guiCapabilitySupported ? "Check Blender support again" : guiFailure || !guiAvailable ? "Retry Blender" : "Start Blender";
  snapshotGlbButton.disabled = !guiReady || !guiLeaseToken || Boolean(blenderGui?.busy) || Boolean(activeRun);
  clearGeneratedButton.disabled = !guiReady || !guiLeaseToken || Boolean(blenderGui?.busy) || Boolean(activeRun);
  closeBlenderButton.disabled = !mounted;
  fullscreenBlenderButton.disabled = !guiReady || Boolean(blenderGui?.busy) || Boolean(activeRun);
  fullscreenBlenderButton.textContent = document.fullscreenElement === guiHost ? "Exit fullscreen" : "Fullscreen editor";
  $("#mode-blender").disabled = !guiCapabilitySupported || Boolean(activeRun);
  $("#mode-glb").disabled = Boolean(activeRun);
  if (languageSelect) languageSelect.disabled = !ready || Boolean(activeRun);
  updateDraftActionControls();
  $("#mode-blender").setAttribute("aria-pressed", String(previewMode === "blender"));
  $("#mode-glb").setAttribute("aria-pressed", String(previewMode === "glb"));
  if (previewMode === "blender") {
    guiHost.hidden = false;
    glbHost.hidden = true;
    modeHelp.textContent = guiDocumentInvalidated
      ? "Blender document changed; editor bridge is resuming. The previous document’s GLB snapshot is stale."
      : guiFatal
        ? `${guiFailure || "Blender runtime stopped safely."} Scene state is uncertain. The last validated GLB snapshot, if present, is stale.`
        : guiAvailable && !guiFailure
        ? guiReady ? "Blender editor is ready. Run Rust or Python to create or replace the generated scene; each successful run replaces its previous generated objects. Other Blender objects stay outside that lease. Snapshot / Update GLB captures the generated objects." : "Start Blender to open the editable workspace; Run can also start it."
        : guiCapabilitySupported
          ? `${guiFailure || "Blender editor has not started."} GLB preview still works. Select Retry Blender to try again.`
          : `Blender UI unavailable: ${guiCapabilityReason} Choose GLB preview to use the preserved headless workflow.`;
  } else {
    guiHost.hidden = true;
    glbHost.hidden = false;
    modeHelp.textContent = guiSnapshotPresent
      ? guiSnapshotFresh ? "GLB captured from the generated scene objects; other Blender objects are not included." : guiFatal ? "Last validated GLB snapshot; stale because Blender scene state is uncertain." : guiSnapshotPreviousDocument ? "This GLB snapshot belongs to the previous Blender document." : "This GLB snapshot is stale. Return to Blender and update it after editing the generated scene objects."
      : `Run ${activeLanguage === "python" ? "Python" : "Rust"} in GLB mode for the headless preview, or create a scene in the Blender editor and snapshot its generated objects.`;
    if (!guiCapabilitySupported && guiCapabilityReason) modeHelp.textContent += ` Blender editor unavailable: ${guiCapabilityReason}`;
    else if (guiFailure) modeHelp.textContent += ` Blender editor: ${guiFailure} Retry Blender when ready.`;
  }
}

function setPreviewMode(mode, explicit = false) {
  if (mode !== "blender" && mode !== "glb") return;
  if (explicit) previewModeExplicitlySelected = true;
  if (mode === "blender" && !guiCapabilitySupported) {
    modeHelp.textContent = `Blender UI unavailable: ${guiFailure || guiCapabilityReason} Choose GLB preview to continue.`;
    return;
  }
  if (mode !== previewMode && !progressContainer.hidden && ready && !activeRun) clearProgress(progressGeneration);
  if (mode === "blender" && previewMode === "glb" && guiScenePresent) {
    guiSnapshotFresh = false;
    if (guiSnapshotPresent) previewBadge.textContent = "GLB snapshot · stale after editing";
  }
  previewMode = mode;
  updateEditorLanguageLabels();
  if (mode === "glb" && guiSnapshotPresent) {
    previewBadge.textContent = guiSnapshotFresh ? "GLB snapshot · current" : "GLB snapshot · stale";
  }
  if (mode === "blender" && guiScenePresent && guiSummary) {
    displayGeometrySummary(guiSummary, guiIdentity);
    previewBadge.textContent = "Blender editor · scene ready";
    viewportEmpty.hidden = true;
    currentPreview = false;
    enablePreviewControls(false, Boolean(preview?.artifact()));
  } else if (mode === "glb" && (guiSnapshotPresent || glbSummary)) {
    displayGeometrySummary(glbSummary, glbIdentity);
    viewportEmpty.hidden = true;
  } else if (mode === "glb" && guiScenePresent) {
    viewportEmpty.hidden = false;
    viewportMessage.textContent = "No GLB snapshot yet. Choose Snapshot / Update GLB to capture the generated scene objects. Other Blender objects are not included.";
    previewBadge.textContent = "No GLB snapshot";
    currentPreview = false;
    enablePreviewControls(false, false);
  } else if (mode === "glb" && !glbSummary) {
    viewportEmpty.hidden = false;
    viewportMessage.textContent = `No GLB preview yet. Run ${activeLanguage === "python" ? "Python" : "Rust"} in GLB mode or start Blender and take a scene snapshot.`;
    currentPreview = false;
    enablePreviewControls(false, false);
  } else if (mode === "blender") {
    currentPreview = false;
    enablePreviewControls(false, Boolean(preview?.artifact()));
    viewportEmpty.hidden = guiFrameVisible;
    if (guiFrameVisible) previewBadge.textContent = guiFatal ? "Blender scene state uncertain · editor retained" : guiDocumentInvalidated ? "Blender document changed · no generated scene" : "Blender editor ready · no generated scene";
    for (const cell of Object.values(stats)) cell.textContent = "—";
  }
  updateGuiActions();
}

function updateGuiState(state, { statusAllowed = true } = {}) {
  if (state && typeof state === "object") {
    if (Object.hasOwn(state, "leaseToken")) guiLeaseToken = typeof state.leaseToken === "string" ? state.leaseToken : null;
    else if (typeof blenderGui?.lease === "string") guiLeaseToken = blenderGui.lease;
    if (state.visibleFrame === true || state.state === "frame-available") {
      guiFrameVisible = true;
      guiFrameWaiter?.resolve();
      guiFrameWaiter = null;
    }
    if (state.state === "busy" && Number.isSafeInteger(state.requestId) && activeRun && previewMode === "blender") {
      guiPendingCreateRequestId = state.requestId;
    }
    if (state.state === "invalidated" && state.fatal !== true) {
      guiSnapshotGeneration += 1;
      guiDocumentInvalidated = true;
      guiSnapshotPreviousDocument = guiSnapshotPresent || Boolean(state.lastSnapshot);
      guiAvailable = true;
      guiFailure = "";
      guiLeaseToken = null;
      guiPendingCreateRequestId = null;
      guiCanceledCreateRequestId = null;
      guiScenePresent = false;
      guiSummary = null;
      if (state.lastSnapshotStale || guiSnapshotPresent) guiSnapshotFresh = false;
      if (guiSnapshotPresent) previewBadge.textContent = "GLB snapshot · previous document";
      else if (previewMode === "blender") previewBadge.textContent = "Blender document changed · no generated scene";
      if (statusAllowed) runtimeNote.textContent = "Blender document changed. Waiting for the editor bridge to resume; the previous document’s GLB snapshot remains stale.";
      appendDiagnostic("blender", "[Blender UI] Document changed; previous generated-scene lease cleared. Waiting for bridge recovery.");
    } else if ((state.state === "document-ready" || state.state === "ready") && state.ready === true && guiDocumentInvalidated && state.fatal !== true) {
      guiDocumentInvalidated = false;
      guiAvailable = true;
      guiFailure = "";
      if (statusAllowed) runtimeNote.textContent = "Blender editor bridge resumed after the document change. Run the current source to create a new generated scene.";
      appendDiagnostic("blender", "[Blender UI] Editor bridge resumed after document load.");
      if (state.lastSnapshot?.source === "create" && !state.lastSnapshotStale) syncActiveGuiScene(state.lastSnapshot);
    } else if (state.fatal === true || state.state === "fatal" || state.state === "poisoned" || state.state === "failed") {
      guiSnapshotGeneration += 1;
      guiDocumentInvalidated = false;
      guiFrameWaiter?.reject(new Error(state.message || "The Blender GUI runtime became unavailable."));
      guiFrameWaiter = null;
      guiAvailable = false;
      guiFailure = state.message || "The Blender editor runtime became unavailable.";
      guiFatal = state.fatal === true || state.state === "fatal" || state.state === "poisoned";
      if (state.visibleFrame === true || blenderGui?.visibleFrame === true) guiFrameVisible = true;
      guiLeaseToken = null;
      if (guiFatal) {
        if (phase.textContent === "Complete · editable Blender scene") setPhase("Last run complete · Blender scene state uncertain", "error");
        $("#scene-stats-label").textContent = "Last validated snapshot geometry";
        $(".scene-stats").setAttribute("aria-label", "Last validated snapshot geometry");
        guiScenePresent = false;
        guiSummary = null;
        if (previewMode === "blender" && guiFrameVisible) previewBadge.textContent = "Blender scene state uncertain · editor retained";
      }
      if (guiSnapshotPresent || state.lastSnapshotStale) guiSnapshotFresh = false;
      if (state.lastSnapshot?.scene) void showLastValidatedSnapshot(state.lastSnapshot);
      if (statusAllowed) runtimeNote.textContent = guiFatal
        ? `${guiFailure} Blender scene state is uncertain. The editor remains open; close it explicitly to discard its contents.${guiSnapshotPresent || state.lastSnapshot?.scene ? " The last validated GLB snapshot remains available and is stale." : " No GLB snapshot is available."}`
        : `${guiFailure} The Blender editor remains available for inspection; switch to GLB preview for the preserved headless path.`;
      appendDiagnostic("blender", `[Blender UI] ${guiFailure}`);
    }
    if (state.state === "ready" && state.ready === true && state.leaseToken && state.lastSnapshot?.source === "create" && !state.lastSnapshotStale) {
      const afterCancel = state.requestId === guiCanceledCreateRequestId;
      syncActiveGuiScene(state.lastSnapshot, { afterCancel, statusAllowed: statusAllowed || afterCancel });
      if (state.requestId === guiPendingCreateRequestId) guiPendingCreateRequestId = null;
      if (afterCancel) guiCanceledCreateRequestId = null;
    }
    if (state.state === "disposed") {
      guiSnapshotGeneration += 1;
      guiFrameWaiter?.reject(new Error("The Blender editor was closed before its canvas became available."));
      guiFrameWaiter = null;
      guiAvailable = false;
      guiLeaseToken = null;
      guiScenePresent = false;
      guiSummary = null;
      guiSnapshotFresh = false;
      guiFrameVisible = false;
    }
  }
  updateGuiActions();
}

function syncActiveGuiScene(snapshot, { afterCancel = false, statusAllowed = true } = {}) {
  if (!snapshot || typeof snapshot.leaseToken !== "string" || snapshot.leaseToken !== guiLeaseToken) return;
  try {
    const summary = summarizeScene(snapshot.scene);
    guiScenePresent = true;
    guiSummary = summary;
    guiIdentity = snapshot.identity ?? guiIdentity;
    if (guiSnapshotPresent) guiSnapshotFresh = false;
    if (previewMode === "blender") {
      displayGeometrySummary(summary, guiIdentity);
      previewBadge.textContent = "Blender editor · scene ready";
      viewportEmpty.hidden = true;
      if (statusAllowed) runtimeNote.textContent = afterCancel
        ? `A ${activeLanguage === "python" ? "Python" : "Rust"} scene completed in Blender after its run was canceled. It is the active generated scene and can be replaced by another successful run.`
        : `The active ${activeLanguage === "python" ? "Python" : "Rust"} scene is ready in Blender. Another successful run replaces its generated objects.`;
    }
    appendDiagnostic("blender", `[Blender UI] Active generated scene confirmed from transport state · ${summary.objects} objects · ${summary.vertices} vertices · ${summary.triangles} triangles.`);
  } catch (error) {
    appendDiagnostic("blender", `[Blender UI state error] ${errorText(error, "Could not summarize the active Blender scene.")}`);
  }
}

async function showLastValidatedSnapshot(snapshot) {
  const generation = ++guiSnapshotGeneration;
  const owner = blenderGui;
  try {
    const summary = await preview.show(snapshot.scene);
    if (generation !== guiSnapshotGeneration || owner !== blenderGui) return;
    guiSnapshotPresent = true;
    guiSnapshotFresh = false;
    guiIdentity = snapshot.identity ?? guiIdentity;
    glbIdentity = snapshot.identity ?? glbIdentity;
    glbSummary = summary;
    displayGeometrySummary(summary, glbIdentity);
    if (previewMode === "glb") {
      viewportEmpty.hidden = true;
      previewBadge.textContent = "Last validated GLB snapshot · stale";
    }
    updateGuiActions();
  } catch (error) {
    appendDiagnostic("blender", `[Blender UI snapshot fallback error] ${errorText(error, "Could not display the last validated snapshot.")}`);
  }
}

function summarizeScene(scene) {
  if (!scene || scene.schema !== "blr-scene-v1" || !Array.isArray(scene.objects)) {
    throw new Error("Blender returned no valid blr-scene-v1 geometry.");
  }
  return {
    objects: scene.objects.length,
    vertices: scene.objects.reduce((total, object) => total + object.positions.length, 0),
    triangles: scene.objects.reduce((total, object) => total + object.triangles.length, 0),
  };
}

function displayGeometrySummary(summary, identity) {
  $("#scene-stats-label").textContent = guiFatal ? "Last validated snapshot geometry" : "Current scene geometry";
  $(".scene-stats").setAttribute("aria-label", $("#scene-stats-label").textContent);
  if (!summary) return;
  stats.objects.textContent = String(summary.objects);
  stats.vertices.textContent = String(summary.vertices);
  stats.triangles.textContent = String(summary.triangles);
  stats.version.textContent = summarizeIdentity(identity);
  hasRunResult = true;
}

function ensureBlenderGui(options = {}) {
  if (guiEnsurePromise) return guiEnsurePromise;
  guiStartupInProgress = true;
  const startup = ensureBlenderGuiOnce(options);
  const attemptInstance = blenderGui;
  const attempt = startup.catch(error => {
    const failedInstance = attemptInstance;
    if (error?.name !== "AbortError" && failedInstance && blenderGui === failedInstance
      && failedInstance.visibleFrame !== true && !guiFrameVisible && !guiLeaseToken && !guiScenePresent) {
      try { failedInstance.dispose(); } catch (disposeError) { appendDiagnostic("blender", `[Blender UI cleanup error] ${errorText(disposeError, "Could not dispose the failed startup.")}`); }
      if (blenderGui === failedInstance) {
        blenderGui = null;
        guiFrameVisible = false;
        guiFrameWaiter = null;
        guiFatal = false;
        guiAvailable = typeof createBlenderGui === "function";
      }
    }
    throw error;
  });
  let shared;
  shared = attempt.finally(() => {
    if (guiEnsurePromise === shared) guiEnsurePromise = null;
    guiStartupInProgress = false;
    updateGuiActions();
  });
  guiEnsurePromise = shared;
  return shared;
}

async function ensureBlenderGuiOnce({ signal, onProgress, isCurrent = () => true } = {}) {
  if (signal?.aborted) throw new DOMException("Blender GUI startup canceled", "AbortError");
  if (!guiAvailable || typeof createBlenderGui !== "function") {
    throw new Error(guiFailure || "The Blender editor is unavailable. Choose GLB preview for the preserved headless workflow.");
  }
  if (!blenderGui) {
    let instance;
    instance = createBlenderGui({
      host: guiHost,
      onStatus: (message) => {
        if (isCurrent() && typeof message === "string") runtimeNote.textContent = message.slice(0, 220);
      },
      onOutput: (record) => {
        if (isCurrent() && record && typeof record.text === "string") {
          const stream = record.stream === "stderr" ? "stderr" : "stdout";
          appendDiagnostic("blender", `[Blender UI ${stream}] ${record.text.slice(0, 4000).replace(/[\r\n]+$/, "")}`, { terminated: /[\r\n]/.test(record.text) });
        }
      },
      onState: state => {
        if (!instance || blenderGui === instance) updateGuiState(state, { statusAllowed: isCurrent() });
      },
      onProgress,
    });
    blenderGui = instance;
  }
  const instance = blenderGui;
  if (!instance.ready) await instance.start();
  if (signal?.aborted) throw new DOMException("Blender GUI startup canceled", "AbortError");
  if (!instance.ready) throw new Error("Blender did not report an initialized editor runtime.");
  if (blenderGui !== instance) throw new Error("The Blender GUI startup was replaced before it completed.");
  guiLeaseToken = instance.lease ?? guiLeaseToken;
  if (instance.visibleFrame === true) guiFrameVisible = true;
  if (!guiFrameVisible) await waitForGuiFrame(signal);
  updateGuiActions();
  return instance;
}

function waitForGuiFrame(signal) {
  if (guiFrameVisible || blenderGui?.visibleFrame === true) return Promise.resolve();
  return new Promise((resolve, reject) => {
    let timer;
    const finish = (error) => {
      clearTimeout(timer);
      signal?.removeEventListener("abort", onAbort);
      guiFrameWaiter = null;
      if (error) reject(error);
      else resolve();
    };
    const onAbort = () => finish(new DOMException("Blender GUI startup canceled", "AbortError"));
    guiFrameWaiter = { resolve: () => finish(), reject: (error) => finish(error) };
    timer = window.setTimeout(() => finish(new Error("The Blender editor started, but its canvas did not become available within 30 seconds.")), 30_000);
    if (signal?.aborted) return onAbort();
    signal?.addEventListener("abort", onAbort, { once: true });
  });
}

async function loadGuiTransport() {
  if (typeof createBlenderGui === "function") {
    guiAvailable = true;
    return true;
  }
  const guiModule = await import("./gui-transport.js?blr_app=0d1793661b4080940d2dc6982dad267747212864dd9a78ada4774d884568cff5");
  if (typeof guiModule.createBlenderGui !== "function") throw new Error("GUI transport is missing createBlenderGui.");
  createBlenderGui = guiModule.createBlenderGui;
  guiAvailable = true;
  return true;
}

async function refreshBlenderCapability() {
  if (typeof checkBlenderCapability !== "function") throw new Error("Blender support check is unavailable.");
  const capability = await checkBlenderCapability();
  guiCapabilitySupported = capability?.supported === true;
  guiCapabilityReason = capabilityMessage(capability);
  if (!guiCapabilitySupported) {
    guiFailure = errorText(new Error(capability?.reason), guiCapabilityReason);
    guiAvailable = false;
    appendDiagnostic("blender", `[Blender UI capability] ${capability?.code || "unavailable"}: ${guiFailure}`);
    updateGuiActions();
    return false;
  }
  guiFailure = "";
  try {
    await loadGuiTransport();
  } catch (error) {
    guiAvailable = false;
    guiFailure = errorText(error, "The Blender GUI transport could not be loaded.");
    appendDiagnostic("blender", `[Blender UI transport error] ${guiFailure}`);
  }
  updateGuiActions();
  return guiAvailable;
}

async function startBlender() {
  if (!ready || activeRun || guiFatal || guiDocumentInvalidated || guiStartupInProgress) return;
  startBlenderButton.disabled = true;
  if (!guiCapabilitySupported) {
    runtimeNote.textContent = "Checking whether this browser can run Blender…";
    const progressId = beginProgress("Checking Blender support");
    setPhase("Checking Blender support", "running");
    try {
      const supported = await refreshBlenderCapability();
      if (!supported) {
        setPreviewMode("glb");
        setPhase("Blender unavailable", "error");
        runtimeNote.textContent = `${guiFailure || guiCapabilityReason} GLB preview remains available. You can check support again later.`;
        return;
      }
      if (!previewModeExplicitlySelected) setPreviewMode("blender");
      runtimeNote.textContent = "Blender support is available. Start Blender to open its editable workspace.";
      setPhase("Blender support available", "ready");
      return;
    } catch (error) {
      guiFailure = errorText(error, "Could not check Blender support.");
      guiCapabilitySupported = false;
      guiAvailable = false;
      guiCapabilityReason = guiFailure;
      setPreviewMode("glb");
      setPhase("Blender unavailable", "error");
      runtimeNote.textContent = `${guiFailure} GLB preview remains available. You can check support again later.`;
      appendDiagnostic("blender", `[Blender UI capability error] ${guiFailure}`);
      return;
    } finally {
      clearProgress(progressId);
      updateGuiActions();
    }
  }
  if (!guiAvailable) {
    try {
      await loadGuiTransport();
    } catch (error) {
      guiFailure = errorText(error, "The Blender GUI transport could not be loaded.");
      guiAvailable = false;
      guiCapabilityReason = "Blender support passed; the editor could not load. GLB preview still works.";
      setPreviewMode("glb");
      setPhase("Blender unavailable", "error");
      runtimeNote.textContent = `${guiFailure} GLB preview remains available. Retry Blender when ready.`;
      appendDiagnostic("blender", `[Blender UI transport error] ${guiFailure}`);
      updateGuiActions();
      return;
    }
  }
  setPreviewMode("blender");
  runtimeNote.textContent = "Starting the actual Blender 5.2 workspace…";
  const progressId = beginProgress("Starting Blender editor");
  setPhase("Starting Blender editor", "running");
  try {
    await ensureBlenderGui({ onProgress: record => reportProgress(progressId, record) });
    guiFailure = "";
    guiCapabilityReason = "Blender support is available.";
    viewportEmpty.hidden = true;
    setPhase("Blender editor ready", "ready");
    runtimeNote.textContent = "Blender editor is ready. Run Rust or Python to create a generated scene; each successful run replaces the previous generated objects. Other Blender objects stay outside that lease. Python can also change any scene object. Snapshot / Update GLB captures the generated objects.";
    appendDiagnostic("blender", "[Blender UI] Workspace initialized. No scene objects were changed.");
  } catch (error) {
    guiFailure = errorText(error, "Blender editor initialization failed.");
    guiAvailable = typeof createBlenderGui === "function";
    guiCapabilityReason = "Blender support passed; the editor failed to start. GLB preview still works.";
    appendDiagnostic("blender", `[Blender UI startup error] ${guiFailure}`);
    setPreviewMode("glb");
    setPhase("Blender editor unavailable", "error");
    runtimeNote.textContent = `${guiFailure} Choose GLB preview to run through the preserved headless path.`;
    appendDiagnostic("blender", `[Blender UI error] ${guiFailure}`);
  } finally {
    clearProgress(progressId);
    updateGuiActions();
  }
}

async function snapshotBlenderScene() {
  if (!blenderGui?.ready || !guiLeaseToken || blenderGui.busy || activeRun) return;
  const owner = blenderGui;
  const leaseToken = guiLeaseToken;
  const generation = ++guiSnapshotGeneration;
  const controller = new AbortController();
  snapshotGlbButton.disabled = true;
  runtimeNote.textContent = "Capturing the current editable Blender scene for GLB preview…";
  try {
    const result = await owner.snapshot({ signal: controller.signal });
    if (generation !== guiSnapshotGeneration || owner !== blenderGui || leaseToken !== guiLeaseToken || guiDocumentInvalidated || guiFatal) return;
    if (!result || result.leaseToken !== leaseToken) throw new Error("Blender snapshot did not match the active generated-scene lease.");
    setPreviewMode("glb");
    const summary = await preview.show(result.scene);
    if (generation !== guiSnapshotGeneration || owner !== blenderGui || leaseToken !== guiLeaseToken || guiDocumentInvalidated || guiFatal) return;
    guiIdentity = result.identity;
    glbIdentity = result.identity;
    glbSummary = summary;
    guiSnapshotPresent = true;
    guiSnapshotFresh = true;
    guiSnapshotPreviousDocument = false;
    hasRunResult = true;
    displayGeometrySummary(summary, guiIdentity);
    currentPreview = $("#preview-host model-viewer") !== null;
    enablePreviewControls(currentPreview, Boolean(preview.artifact()));
    previewBadge.textContent = previewMode === "glb" ? "GLB snapshot · current" : "Scene · GLB snapshot updated";
    viewportEmpty.hidden = true;
    runtimeNote.textContent = `GLB snapshot updated from the generated scene objects. Other Blender objects are not included. ${summary.objects} objects, ${summary.vertices} vertices, ${summary.triangles} triangles.`;
    appendDiagnostic("preview", `[snapshot] Generated Blender scene objects copied to GLB preview · ${summary.objects} objects · ${summary.vertices} vertices · ${summary.triangles} triangles.`);
    updateGuiActions();
  } catch (error) {
    if (generation !== guiSnapshotGeneration || owner !== blenderGui || leaseToken !== guiLeaseToken || guiDocumentInvalidated || guiFatal) return;
    const reason = errorText(error, "Blender snapshot failed.");
    runtimeNote.textContent = guiFatal
      ? `${reason} Blender scene state is uncertain; close the editor explicitly to discard it.`
      : `${reason} The Blender scene remains open and editable.`;
    appendDiagnostic("error", `[snapshot error] ${reason}`);
  } finally {
    updateGuiActions();
  }
}

// Datablocks such as a mesh shared with an Alt-D duplicate stay in Blender when their lease ends.
function relinquishedNote(count) {
  if (!Number.isSafeInteger(count) || count <= 0) return "";
  return ` Kept ${count} generated datablock${count === 1 ? "" : "s"} still used by other Blender data.`;
}

async function clearGeneratedObjects() {
  if (!blenderGui?.ready || !guiLeaseToken || blenderGui.busy || activeRun) return;
  const owner = blenderGui;
  const generation = guiSnapshotGeneration;
  const clearingLease = guiLeaseToken;
  clearGeneratedButton.disabled = true;
  runtimeNote.textContent = "Removing only objects from the active generated-scene lease…";
  try {
    const result = await owner.reset({});
    if (generation !== guiSnapshotGeneration || owner !== blenderGui || guiDocumentInvalidated || guiFatal) return;
    if (!result?.reset || result.leaseToken !== clearingLease) throw new Error("Blender did not confirm reset of the active generated-scene lease.");
    guiLeaseToken = null;
    guiScenePresent = false;
    guiSummary = null;
    guiIdentity = result.identity ?? guiIdentity;
    if (guiSnapshotPresent) guiSnapshotFresh = false;
    if (previewMode === "blender") {
      for (const cell of Object.values(stats)) cell.textContent = "—";
      hasRunResult = false;
    }
    previewBadge.textContent = guiSnapshotPresent ? "GLB snapshot · stale after reset" : "Generated objects cleared";
    const relinquished = result.relinquished ?? 0;
    runtimeNote.textContent = `Cleared ${result.removed ?? 0} generated object${result.removed === 1 ? "" : "s"}.${relinquishedNote(relinquished)} User-created Blender objects remain.`;
    appendDiagnostic("blender", `[Blender UI] Cleared generated objects · removed ${result.removed ?? 0} · missing ${result.missing ?? 0} · relinquished ${relinquished}.`);
    updateGuiActions();
  } catch (error) {
    if (generation !== guiSnapshotGeneration || owner !== blenderGui || guiDocumentInvalidated || guiFatal) return;
    const reason = errorText(error, "Could not clear generated Blender objects.");
    runtimeNote.textContent = guiFatal
      ? `${reason} Blender scene state is uncertain; the editor remains open until explicitly closed.`
      : `${reason} Existing Blender contents remain available for inspection.`;
    appendDiagnostic("blender", `[Blender UI reset error] ${reason}`);
  } finally {
    updateGuiActions();
  }
}

function closeBlenderEditor() {
  if (!blenderGui) return;
  if (!window.confirm("Close the Blender editor? Unsaved Blender edits will be lost. This cannot be undone.")) return;
  const gui = blenderGui;
  if (activeRun) {
    cancelRun();
    if (activeRun) return;
  }
  guiSnapshotGeneration += 1;
  if (blenderGui === gui) gui.dispose();
  blenderGui = null;
  guiAvailable = typeof createBlenderGui === "function";
  guiLeaseToken = null;
  guiScenePresent = false;
  guiSummary = null;
  guiSnapshotFresh = false;
  guiFatal = false;
  guiDocumentInvalidated = false;
  previewBadge.textContent = guiSnapshotPresent ? "GLB snapshot · stale after editor closed" : "Blender editor closed";
  runtimeNote.textContent = "Blender editor closed. Its unsaved edits are gone; the GLB snapshot remains available if one exists.";
  appendDiagnostic("blender", "[Blender UI] Editor closed after explicit confirmation.");
  updateGuiActions();
}

async function toggleBlenderFullscreen() {
  if (!blenderGui?.ready || !guiFrameVisible || activeRun || blenderGui.busy) return;
  setPreviewMode("blender");
  try {
    if (document.fullscreenElement === guiHost) {
      await document.exitFullscreen();
    } else if (typeof guiHost.requestFullscreen === "function") {
      await guiHost.requestFullscreen();
    } else {
      throw new Error("Fullscreen is unavailable in this browser.");
    }
  } catch (error) {
    runtimeNote.textContent = errorText(error, "Could not change Blender fullscreen mode.");
  } finally {
    updateGuiActions();
  }
}

function clearScene(message = "Your Blender-created mesh will appear here.") {
  preview.clear();
  glbSummary = null;
  glbIdentity = null;
  currentPreview = false;
  hasRunResult = false;
  enablePreviewControls(false);
  viewportEmpty.hidden = false;
  viewportMessage.textContent = message;
  previewBadge.textContent = "Waiting for a run";
  for (const cell of Object.values(stats)) cell.textContent = "—";
}

function errorText(error, fallback) {
  const message = error instanceof Error && error.message ? error.message : fallback;
  return message.length > 1600 ? `${message.slice(0, 1600)} … [error text truncated]` : message;
}

function capabilityMessage(capability) {
  if (capability?.supported === true) return "This browser can start the Blender editor.";
  const code = capability?.code;
  if (code === "insecure_context") return "Blender editor needs a secure page (HTTPS or localhost). GLB preview still works.";
  if (code === "isolation_unavailable") return "Blender editor needs browser isolation, which is unavailable here. GLB preview still works.";
  if (code === "webgpu_unavailable" || code === "no_adapter" || code === "adapter_unavailable" || code === "device_unavailable") {
    return "Blender editor needs WebGPU support, which this browser could not provide. GLB preview still works.";
  }
  if (code === "timeout") return "Blender support could not be confirmed in time. GLB preview still works.";
  return "Blender support could not be confirmed in this browser. GLB preview still works.";
}

function formatGuestBoundary(value) {
  if (value === undefined || value === null) return null;
  if (typeof value === "string") return value.slice(0, 2048);
  try {
    const serialized = JSON.stringify(value);
    return typeof serialized === "string" ? serialized.slice(0, 2048) : "[guest boundary metadata unavailable]";
  } catch {
    return "[guest boundary metadata could not be serialized]";
  }
}

function validateGuestBoundary(boundary) {
  if (!boundary || typeof boundary !== "object" || Array.isArray(boundary)) return false;
  const imports = boundary.wasmImports;
  return Array.isArray(imports)
    && imports.length > 0
    && imports.length <= 256
    && imports.every((value) => {
      if (typeof value !== "string") return false;
      const separator = value.indexOf(".");
      return separator > 0
        && value.slice(0, separator) === "wasi_snapshot_preview1"
        && SUPPORTED_WASI_IMPORTS.has(value.slice(separator + 1));
    })
    && Number.isSafeInteger(boundary.memoryMaxBytes)
    && boundary.memoryMaxBytes > 0
    && boundary.memoryMaxBytes <= MAX_GUEST_MEMORY_BYTES
    && boundary.preopens === 0
    && boundary.workerTerminated === true
    && boundary.termination === "completed";
}

function parseSceneCommands(stdout) {
  if (typeof stdout !== "string") throw new Error("Rust compiler returned no scene-command output.");
  const lines = stdout.split(/\r?\n/);
  const prefix = "BLR_SCENE_COMMANDS ";
  const payloads = lines.filter((line) => line.startsWith(prefix));
  if (payloads.length !== 1) throw new Error("Expected exactly one BLR_SCENE_COMMANDS JSON line on Rust stdout.");
  const outputLines = lines.filter((line) => line.trim() && !line.startsWith(prefix));
  const json = payloads[0].slice(prefix.length);
  const bytes = new TextEncoder().encode(json).byteLength;
  if (bytes > MAX_COMMAND_BYTES) throw new Error("Scene commands exceed the 256 KiB protocol limit.");
  let commands;
  try {
    commands = JSON.parse(json);
  } catch {
    throw new Error("Rust emitted invalid scene-command JSON.");
  }
  if (!commands || typeof commands !== "object" || Array.isArray(commands) || commands.schema !== "blr-scene-commands-v1" || !Array.isArray(commands.objects)) {
    throw new Error('Rust output must use the "blr-scene-commands-v1" schema.');
  }
  return { json, bytes, outputLines };
}

function isCurrentRun(run) {
  return activeRun === run && !run.controller.signal.aborted && run.statusActive !== false;
}

function onOutput(run, record) {
  if (!isCurrentRun(run) || !record || typeof record.text !== "string") return;
  const stream = record.stream === "stderr" ? "stderr" : "stdout";
  run.streamedStreams.add(stream);
  if (run.guestStarted) run.guestStreamedStreams.add(stream);
  const clipped = record.text.length > 4000 ? `${record.text.slice(0, 4000)} … [output chunk truncated]` : record.text;
  appendDiagnostic(run.outputClass, `[${stream}] ${clipped.replace(/[\r\n]+$/, "")}`, { terminated: /[\r\n]/.test(record.text) });
}

function onStatus(run, message) {
  if (!isCurrentRun(run)) return;
  const text = typeof message === "string" ? message : "Working…";
  if (/Running compiled Rust guest/i.test(text)) {
    run.guestStarted = true;
    run.outputClass = "guest";
    endMetric(run, "compile");
    startMetric(run, "guest");
  }
  runtimeNote.textContent = text.slice(0, 220);
  if (stages.blender.dataset.state === "running") {
    setPhase(/isolation/i.test(text) ? "Preparing browser isolation" : "Running Blender", "running");
    setStage("blender", "running", text);
  } else if (stages.compile.dataset.state === "running") {
    setPhase(run.language === "python" ? "Preparing Python" : "Compiling Rust", "running");
    setStage("compile", "running", text);
  }
}

async function runCurrentSource() {
  if (!ready || activeRun || !activeExample || editor.disabled) return;
  if (previewMode === "blender" && guiDocumentInvalidated) {
    setPhase("Blender document changed", "running");
    runtimeNote.textContent = "Waiting for the Blender editor bridge to resume after document load before creating a new scene.";
    return;
  }
  if (previewMode === "blender" && !guiAvailable) {
    setPhase("Blender editor unavailable", "error");
    runtimeNote.textContent = `${guiFailure || "The actual Blender editor is unavailable."} Choose GLB preview for the preserved headless Blender-to-GLB workflow.`;
    appendDiagnostic("blender", `[Blender UI unavailable] ${runtimeNote.textContent}`);
    return;
  }
  if (!sourceWithinLimit(editor.value)) {
    setPhase("Source too large", "error");
    runtimeNote.textContent = "Source exceeds the 256 KiB limit. Reduce it before running; your text remains in the editor.";
    appendDiagnostic("error", "[input error] Source exceeds the 256 KiB limit; no compiler or runtime started.");
    return;
  }
  saveDraft();
  const run = {
    id: ++runSerial,
    controller: new AbortController(),
    language: activeLanguage,
    entryPoint: activeLanguage === "rust" ? activeRustEntryPoint : null,
    source: editor.value,
    hadGlbPreview: Boolean(glbSummary || guiSnapshotPresent),
    streamedStreams: new Set(),
    guestStreamedStreams: new Set(),
    guestStarted: false,
    outputClass: "compiler",
    pythonDispatched: false,
    runtimeDispatched: false,
    guiInstanceBeforeRun: blenderGui,
    statusActive: true,
  };
  activeRun = run;
  run.metrics = { compile: null, guest: null, blender: null, preview: null };
  run.metricStarts = {};
  run.sizes = { wasm: null, commands: null, glb: null };
  renderMetrics(run);
  entrypointSelect.disabled = true;
  run.progressId = beginProgress(`Starting ${run.language === "python" ? "Python" : "Rust"} run`);
  updateGuiActions();
  resetStages();
  clearDiagnostics();
  runPanel.setAttribute("aria-busy", "true");
  cancelButton.hidden = false;
  setRunButton("Running…", true);
  resetButton.disabled = true;
  select.disabled = true;
  editor.disabled = true;
  setPhase(run.language === "python" ? "Preparing Python run" : "Starting Rust compile", "running");
  setStage("compile", "running", run.language === "python" ? "Preparing Python source" : "Starting compiler");
  runtimeNote.textContent = run.language === "python"
    ? "Python runs inside Blender with access to bpy and the current scene."
    : "Starting the Rust compiler. Runtime assets load only for an explicit run.";
  const options = {
    signal: run.controller.signal,
    onStatus: (text) => onStatus(run, text),
    onOutput: (record) => onOutput(run, record),
    onProgress: (record) => { if (isCurrentRun(run)) reportProgress(run.progressId, record); },
    exampleInputs,
  };
  let parsedCommands = null;

  try {
    appendDiagnostic("source", `[source] ${activeExample.title} · ${run.language} · ${run.source.length} characters`);
    if (run.language === "rust" && previewMode === "blender" && guiCapabilitySupported) {
      const isCurrent = () => isCurrentRun(run);
      run.guiStartupPromise = ensureBlenderGui({
        signal: run.controller.signal,
        isCurrent,
        onProgress: record => { if (isCurrent()) reportProgress(run.progressId, record); },
      }).then(gui => ({ gui }), error => {
        if (run.controller.signal.aborted && error?.name === "AbortError") return { error };
        guiFailure = errorText(error, "Blender editor initialization failed.");
        guiCapabilityReason = "Blender support passed; the editor failed to start. GLB preview still works.";
        updateGuiActions();
        return { error };
      });
    }
    if (run.language === "rust") {
      startMetric(run, "compile");
      const compiled = await compileRust(run.source, { ...options, entryPoint: run.entryPoint });
      if (activeRun !== run || run.controller.signal.aborted) return;
      endMetric(run, "compile");
      endMetric(run, "guest");
      if (compiled?.stage === "run" && compiled.wasmByteLength > 0) recordSize(run, "wasm", compiled.wasmByteLength);
      lastGuestBoundaryProof = formatGuestBoundary(compiled?.guestBoundary);
      if (lastGuestBoundaryProof) {
        const boundary = compiled?.guestBoundary;
        appendDiagnostic("guest", `[guest boundary] ${lastGuestBoundaryProof}`);
        if (validateGuestBoundary(boundary)) {
          const memoryMiB = boundary.memoryMaxBytes / (1024 * 1024);
          appendDiagnostic("guest", `[guest boundary summary] Guest Wasm imports: ${boundary.wasmImports.length} allowlisted wasi_snapshot_preview1 functions only; memory max: ${memoryMiB} MiB; preopens: 0; worker terminated: true.`);
        }
      }
      if (!compiled || compiled.ok !== true || compiled.exitCode !== 0) {
        const failedDuringGuestRun = compiled?.stage === "run";
        setStage("compile", failedDuringGuestRun ? "complete" : "error", failedDuringGuestRun ? "Rust compiled; guest execution failed" : "Compilation failed");
        const streamed = failedDuringGuestRun ? run.guestStreamedStreams : run.streamedStreams;
        for (const stream of ["stderr", "stdout"]) {
          if (typeof compiled?.[stream] === "string" && compiled[stream] && !streamed.has(stream)) {
            const label = failedDuringGuestRun ? `guest ${stream}` : `compiler ${stream}`;
            const clipped = compiled[stream].length > 12000 ? `${compiled[stream].slice(0, 12000)} … [fallback output truncated]` : compiled[stream];
            appendDiagnostic(failedDuringGuestRun ? "guest" : "compiler", `[${label}] ${clipped}`);
          }
        }
        throw new Error(`Rust ${failedDuringGuestRun ? "guest run" : "compilation"} failed with exit code ${compiled?.exitCode ?? "unknown"}. See diagnostics above.`);
      }
      setStage("compile", "complete", `Rust ${compiled.compilerVersion ?? "compiler"} succeeded`);
      appendDiagnostic("compiler", `[compile] Success · ${compiled.compilerVersion ?? "Rust"}`);
      if (compiled.stage !== "run") throw new Error("The compiler returned without running the compiled Rust guest.");
      if (!validateGuestBoundary(compiled.guestBoundary)) {
        throw new Error("The compiled Rust guest did not provide a valid bounded WASI isolation proof. Blender was not started.");
      }
      appendDiagnostic("guest", `[guest] Completed · exit ${compiled.exitCode ?? 0}.`);
      try {
        parsedCommands = parseSceneCommands(compiled.stdout);
      } catch (error) {
        setStage("compile", "error", "Scene-command output was invalid");
        throw error;
      }
      recordSize(run, "commands", parsedCommands.bytes);
      if (!run.guestStreamedStreams.has("stdout")) {
        for (const line of parsedCommands.outputLines) appendDiagnostic("guest", `[guest stdout] ${line.slice(0, 2000)}`);
      }
      if (compiled.stderr && !run.guestStreamedStreams.has("stderr")) {
        const clipped = compiled.stderr.length > 12000 ? `${compiled.stderr.slice(0, 12000)} … [fallback output truncated]` : compiled.stderr;
        appendDiagnostic("guest", `[guest stderr] ${clipped}`);
      }
    } else {
      if (typeof run.source !== "string" || !run.source.trim()) throw new Error("Python source is empty.");
      setStage("compile", "complete", "Python source ready");
      setPhase("Starting Python run", "running");
      appendDiagnostic("python", "[python] Sending source to Blender's embedded Python runtime.");
    }

    if (run.controller.signal.aborted || activeRun !== run) return;
    setPhase(previewMode === "blender" ? "Starting Blender editor" : "Starting headless Blender", "running");
    setStage("blender", "running", previewMode === "blender" ? "Creating scene in persistent Blender editor" : "Starting isolated Blender frame");
    runtimeNote.textContent = previewMode === "blender"
      ? `${run.language === "python" ? "Python" : "Rust"} source ready. Sending it to the persistent Blender editor…`
      : `Starting headless Blender ${run.language === "python" ? "Python" : "Rust"} scene execution…`;
    appendDiagnostic("blender", previewMode === "blender"
      ? `[runtime] Running ${run.language} in the persistent Blender GUI.`
      : `[runtime] Running ${run.language} in isolated headless Blender.`);
    run.outputClass = "blender";
    startMetric(run, "blender");
    let result;
    if (previewMode === "blender") {
      let gui;
      if (run.guiStartupPromise) {
        const startup = await run.guiStartupPromise;
        if (activeRun !== run || run.controller.signal.aborted) return;
        if (startup.error) throw startup.error;
        gui = startup.gui;
      } else {
        gui = await ensureBlenderGui({
          signal: run.controller.signal,
          isCurrent: () => activeRun === run && !run.controller.signal.aborted && run.statusActive,
          onProgress: options.onProgress,
        });
      }
      if (run.language === "python") {
        run.pythonDispatched = true;
        run.runtimeDispatched = true;
        cancelButton.textContent = "Stop Python (close Blender)";
        result = await gui.runPython(run.source, { signal: run.controller.signal, onProgress: options.onProgress });
      } else {
        run.runtimeDispatched = true;
        result = await gui.createScene(parsedCommands.json, { signal: run.controller.signal, onProgress: options.onProgress });
      }
    } else {
      result = run.language === "python"
        ? await runPythonScene(run.source, options)
        : await runBlenderScene(parsedCommands.json, options);
    }
    if (activeRun !== run || run.controller.signal.aborted) return;
    endMetric(run, "blender");
    if (run.language === "python") {
      appendPythonDiagnostics(result);
      if (result?.ok === false) {
        run.pythonFailurePreservesLease = previewMode === "blender" && typeof result.leaseToken === "string" && result.leaseToken === guiLeaseToken;
        throw new Error("Python execution failed in Blender. See the traceback above; the previous generated scene is preserved where the bridge could keep it.");
      }
    }
    if (!result || !result.scene) throw new Error("Blender runtime returned no scene geometry.");
    setStage("blender", "complete", "Blender returned scene geometry");
    if (previewMode === "blender") {
      if (typeof result.leaseToken !== "string" || !result.leaseToken || !result.identity) {
        throw new Error("Blender GUI did not return its validated scene lease and runtime identity.");
      }
      $("#scene-stats-label").textContent = "Current scene geometry";
      $(".scene-stats").setAttribute("aria-label", "Current scene geometry");
      const summary = summarizeScene(result.scene);
      guiLeaseToken = result.leaseToken;
      guiIdentity = result.identity;
      guiScenePresent = true;
      guiSummary = summary;
      if (guiSnapshotPresent) guiSnapshotFresh = false;
      viewportEmpty.hidden = true;
      stats.objects.textContent = String(summary.objects);
      stats.vertices.textContent = String(summary.vertices);
      stats.triangles.textContent = String(summary.triangles);
      stats.version.textContent = summarizeIdentity(guiIdentity);
      hasRunResult = true;
      currentPreview = false;
      previewBadge.textContent = "Blender editor · scene ready";
      setStage("preview", "complete", "Editable scene in the actual Blender workspace");
      setPhase("Complete · editable Blender scene", "ready");
      runtimeNote.textContent = `${run.language === "python" ? "Python" : "Generated"} scene is live in Blender 5.2 and remains editable. ${summary.objects} objects, ${summary.vertices} vertices, ${summary.triangles} triangles. Snapshot explicitly to update GLB.`;
      appendDiagnostic("blender", `[Blender UI] ${run.language === "python" ? "Python" : "Generated"} scene ready · ${summary.objects} objects · ${summary.vertices} vertices · ${summary.triangles} triangles · Blender ${summarizeIdentity(result.identity)}.`);
      if (result.relinquished > 0) appendDiagnostic("blender", `[Blender UI] Replaced scene:${relinquishedNote(result.relinquished)}`);
      updateGuiActions();
      updateEditorLanguageLabels();
      return;
    }
    startMetric(run, "preview");
    appendDiagnostic("blender", "[runtime] Blender scene received. Preparing browser mesh preview.");
    setPhase("Preparing mesh preview", "running");
    setStage("preview", "running", "Building interactive GLB preview");
    if (!Array.isArray(result.scene.objects) || result.scene.objects.length === 0) {
      clearScene("Blender completed successfully and returned an empty scene. There is no mesh to preview.");
      hasRunResult = true;
      glbSummary = { objects: 0, vertices: 0, triangles: 0 };
      glbIdentity = result.identity;
      stats.objects.textContent = "0";
      stats.vertices.textContent = "0";
      stats.triangles.textContent = "0";
      stats.version.textContent = summarizeIdentity(result.identity);
      previewBadge.textContent = "Empty scene · run complete";
      setStage("preview", "complete", "Empty scene; no mesh preview to build");
      setPhase("Complete · empty scene", "ready");
      runtimeNote.textContent = "Run complete. Blender returned no mesh objects.";
      appendDiagnostic("preview", "[preview] Empty scene · 0 objects · no GLB artifact.");
      setRunButton("Run again");
      return;
    }
    const summary = await preview.show(result.scene);
    if (activeRun !== run || run.controller.signal.aborted) return;
    recordSize(run, "glb", preview.artifact()?.size);
    setSceneSummary(summary, result.identity);
    setStage("preview", "complete", currentPreview ? "Interactive browser preview ready" : "Viewer unavailable; GLB download ready");
    setPhase(currentPreview ? "Complete" : "Complete · download available", "ready");
    runtimeNote.textContent = currentPreview
      ? `Run complete. ${run.language === "python" ? "Python executed" : "Rust compiled"} and Blender returned the displayed mesh.`
      : "Blender returned the mesh, but this browser could not show the interactive preview. The run-specific GLB is available to download.";
    appendDiagnostic("preview", `[preview] ${currentPreview ? "Interactive preview ready" : "Mesh ready; interactive preview unavailable"} · ${summary.objects} objects · ${summary.vertices} vertices · ${summary.triangles} triangles · Blender ${summarizeIdentity(result.identity)}.`);
    setRunButton("Run again");
  } catch (error) {
    if (activeRun !== run || run.controller.signal.aborted) return;
    run.statusActive = false;
    let reason = errorText(error, "The run failed for an unknown reason.");
    const guiOperationFailed = previewMode === "blender" && stages.blender.dataset.state === "running";
    if (stages.blender.dataset.state === "running") setStage("blender", "error", "Blender run failed");
    else if (stages.compile.dataset.state === "running") setStage("compile", "error", `${run.language === "python" ? "Python preparation" : "Rust compile"} failed`);
    else if (stages.preview.dataset.state === "running") setStage("preview", "error", "Mesh preview failed");
    setPhase("Run failed", "error");
    const guiUnavailableAfterFailure = guiOperationFailed && (!blenderGui?.ready || guiFatal);
    if (guiUnavailableAfterFailure) {
      guiFailure = reason;
      guiCapabilityReason = "Blender support passed; the editor became unavailable. GLB preview still works.";
      guiAvailable = false;
      appendDiagnostic("blender", `[Blender UI runtime error] ${reason}`);
      setPreviewMode("glb");
    }
    if (guiUnavailableAfterFailure && !run.runtimeDispatched && !run.guiInstanceBeforeRun && blenderGui && !guiLeaseToken && !guiScenePresent) {
      try { blenderGui.dispose(); } catch (disposeError) { appendDiagnostic("blender", `[Blender UI cleanup error] ${errorText(disposeError, "Could not dispose the failed startup.")}`); }
      blenderGui = null;
      guiFrameVisible = false;
      guiFrameWaiter = null;
      guiAvailable = typeof createBlenderGui === "function";
    }
    if (guiUnavailableAfterFailure && !run.runtimeDispatched) {
      try {
        endMetric(run, "blender");
        startMetric(run, "blender");
        const fallback = run.language === "python"
          ? await runPythonScene(run.source, options)
          : await runBlenderScene(parsedCommands.json, options);
        if (activeRun !== run || run.controller.signal.aborted) return;
        endMetric(run, "blender");
        if (run.language === "python") appendPythonDiagnostics(fallback);
        if (run.language === "python" && fallback?.ok === false) {
          throw new Error("Python execution failed in the headless Blender fallback.");
        }
        if (!fallback?.scene) throw new Error("Headless Blender returned no scene geometry.");
        startMetric(run, "preview");
        if (!Array.isArray(fallback.scene.objects) || fallback.scene.objects.length === 0) {
          clearScene("Blender editor could not start. Headless Blender completed with an empty scene.");
          glbSummary = { objects: 0, vertices: 0, triangles: 0 };
          glbIdentity = fallback.identity;
          hasRunResult = true;
          setPhase("Complete · GLB fallback", "ready");
          setStage("blender", "complete", "Headless Blender fallback completed");
          setStage("preview", "complete", "Empty scene returned");
        } else {
          const summary = await preview.show(fallback.scene);
          if (activeRun !== run || run.controller.signal.aborted) return;
          recordSize(run, "glb", preview.artifact()?.size);
          setSceneSummary(summary, fallback.identity);
          setPhase("Complete · GLB fallback", "ready");
          setStage("blender", "complete", "Headless Blender fallback completed");
          setStage("preview", "complete", "GLB fallback preview ready");
        }
        runtimeNote.textContent = `Blender editor could not start (${reason}). ${run.language === "python" ? "Python ran in the headless Blender fallback." : "Rust ran in the headless Blender fallback."} The GLB preview is ready.`;
        appendDiagnostic("fallback", `[fallback] Headless Blender GLB preview ready after GUI startup failed · ${run.language}.`);
        updateGuiActions();
        updateEditorLanguageLabels();
        return;
      } catch (fallbackError) {
        reason = `${reason} Headless GLB fallback failed: ${errorText(fallbackError, "unknown fallback failure")}`;
      }
    }
    runtimeNote.textContent = guiOperationFailed
      ? `${reason} ${run.pythonFailurePreservesLease ? "The previous generated Blender scene remains editable." : guiUnavailableAfterFailure ? `${guiFatal ? "Switched to GLB preview. The last validated scene is shown as a stale snapshot when available." : run.hadGlbPreview ? "Switched to GLB preview. The last validated snapshot remains available and may be stale." : "Switched to GLB preview. No GLB snapshot is available yet."} Close Blender after inspecting it.` : "The Blender workspace remains open. Switch to GLB preview for the headless route."}`
        : previewMode === "glb" && run.hadGlbPreview
        ? `${reason} The previous GLB preview remains available.`
        : previewMode === "blender" && guiLeaseToken
          ? `${reason} The previous generated Blender scene remains editable.`
        : reason;
    appendDiagnostic("error", `[error] ${reason}`);
    setRunButton("Retry run");
  } finally {
    if (activeRun === run) {
      freezeMetrics(run);
      run.statusActive = false;
      activeRun = null;
      cancelButton.hidden = true;
      cancelButton.textContent = "Cancel run";
      editor.disabled = false;
      select.disabled = false;
      resetButton.disabled = false;
      runPanel.setAttribute("aria-busy", "false");
      clearProgress(run.progressId);
      updateEditorLanguageLabels();
      if (phase.dataset.state === "error") setRunButton("Retry run", false);
      updateGuiActions();
    }
  }
}

function cancelRun() {
  const run = activeRun;
  if (!run) return;
  if (run.pythonDispatched && previewMode === "blender") {
    if (!window.confirm("Python is running inside Blender and cannot be safely interrupted. Close the editor runtime to stop it? Unsaved Blender edits will be lost.")) return;
    blenderGui?.dispose();
    blenderGui = null;
    guiAvailable = guiCapabilitySupported;
    guiLeaseToken = null;
    guiScenePresent = false;
    guiSummary = null;
    guiSnapshotFresh = false;
  }
  if (guiPendingCreateRequestId !== null) guiCanceledCreateRequestId = guiPendingCreateRequestId;
  freezeMetrics(run);
  run.statusActive = false;
  activeRun = null;
  run.controller.abort();
  clearProgress(run.progressId);
  if (previewMode === "glb" && !run.hadGlbPreview) clearScene("Run canceled. You can edit the source and try again.");
  setPhase("Canceled", "idle");
  setStage("compile", "idle");
  setStage("blender", "idle");
  setStage("preview", "idle");
  appendDiagnostic("cancel", "[cancel] Run canceled. Any late output from this run is ignored.");
  runtimeNote.textContent = run.pythonDispatched && previewMode === "blender"
    ? "Python stopped by closing Blender. Any unsaved editor changes were discarded; retry is available."
    : previewMode === "blender"
      ? "Run canceled. Existing Blender edits and the previous generated scene remain; retry is available."
      : "Run canceled. The previous GLB preview remains available; retry is available.";
  runPanel.setAttribute("aria-busy", "false");
  cancelButton.hidden = true;
  cancelButton.textContent = "Cancel run";
  editor.disabled = false;
  select.disabled = false;
  resetButton.disabled = false;
  updateEditorLanguageLabels();
  updateGuiActions();
}

async function loadExamples(inputs) {
  const data = inputs?.manifest;
  const libraryPin = data?.authoringLibrary;
  if (!data || data.schema !== "blr-rust-demo-examples-v2" || data.helperModule !== "blr_demo.rs"
    || !/^[a-f0-9]{64}$/.test(data.helperSha256 || "") || data.compilerTarget !== "wasm32-wasip1"
    || !libraryPin || typeof libraryPin !== "object" || Array.isArray(libraryPin)
    || libraryPin.file !== "libblr.rlib" || !Number.isSafeInteger(libraryPin.bytes) || libraryPin.bytes <= 0
    || !/^[a-f0-9]{64}$/.test(libraryPin.sha256 || "")
    || inputs.librarySha256 !== libraryPin.sha256 || !(inputs.library instanceof Uint8Array)
    || inputs.library.byteLength !== libraryPin.bytes
    || !Array.isArray(data.examples) || data.examples.length === 0 || data.examples.length > 12) {
    throw new Error("The examples manifest is invalid or targets an unsupported compiler.");
  }
  const libraryHash = Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", inputs.library)), byte => byte.toString(16).padStart(2, "0")).join("");
  if (libraryHash !== libraryPin.sha256) throw new Error("The verified Rust authoring library did not match the examples manifest.");
  if (inputs.helperSha256 !== data.helperSha256 || !(inputs.helper instanceof Uint8Array) || typeof inputs.helperText !== "string") {
    throw new Error("The verified Rust helper input did not match the examples manifest.");
  }
  const ids = new Set();
  const siteLanguages = Array.isArray(data.languages) ? data.languages : null;
  examples = data.examples.map((example, index) => {
    if (!example || typeof example.id !== "string" || typeof example.title !== "string" || typeof example.source !== "string"
      || !example.id || example.id.length > 80 || !example.title || example.title.length > 120 || ids.has(example.id)
      || example.rustEntryPoint !== "scene") {
      throw new Error(`Example ${index + 1} has an invalid or duplicate id, title, or source.`);
    }
    if (!sourceWithinLimit(example.source)) throw new Error(`Example ${index + 1} exceeds the 256 KiB source limit.`);
    if (example.pythonSource !== undefined && (typeof example.pythonSource !== "string" || !sourceWithinLimit(example.pythonSource))) {
      throw new Error(`Example ${index + 1} has invalid or oversized Python source.`);
    }
    const languages = Array.isArray(example.languages) ? example.languages : siteLanguages ?? ["rust", ...(typeof example.pythonSource === "string" ? ["python"] : [])];
    if (!languages.includes("rust") || languages.some(language => language !== "rust" && language !== "python")
      || (languages.includes("python") && typeof example.pythonSource !== "string")) {
      throw new Error(`Example ${index + 1} has an invalid language list or is missing Python source.`);
    }
    ids.add(example.id);
    return {
      id: example.id,
      title: example.title,
      description: typeof example.description === "string" ? example.description : "",
      source: example.source,
      rustEntryPoint: example.rustEntryPoint,
      pythonSource: example.pythonSource,
      languages: [...languages],
    };
  });
  exampleInputs = inputs;
  select.replaceChildren();
  for (const example of examples) {
    const option = document.createElement("option");
    option.value = example.id;
    option.textContent = example.title;
    select.append(option);
  }
  select.disabled = false;
  selectExample(examples[0].id);
}

function checkIsolation() {
  if (typeof Worker === "undefined") throw new Error("This browser does not support workers required by the playground.");
  if (!window.blrIsolationReady || typeof window.blrIsolationReady.then !== "function") {
    throw new Error("Browser isolation did not initialize. Reload the page and retry.");
  }
  return window.blrIsolationReady;
}

async function prepare() {
  const initialProgress = beginProgress("Loading examples and checking browser support");
  try {
    runtimeNote.textContent = "Loading BLR…";
    const [compilerModule, blenderModule, viewerModule, inputModule, capabilityModule] = await Promise.all([
      import("./compiler.js?blr_app=0d1793661b4080940d2dc6982dad267747212864dd9a78ada4774d884568cff5"),
      import("./blender-runner.js?blr_app=0d1793661b4080940d2dc6982dad267747212864dd9a78ada4774d884568cff5"),
      import("./scene-viewer.js?blr_app=0d1793661b4080940d2dc6982dad267747212864dd9a78ada4774d884568cff5"),
      import("./compiler-inputs.js?blr_app=0d1793661b4080940d2dc6982dad267747212864dd9a78ada4774d884568cff5"),
      import("./gui-capability.js?blr_app=0d1793661b4080940d2dc6982dad267747212864dd9a78ada4774d884568cff5"),
    ]);
    if (typeof compilerModule.compileRust !== "function" || typeof blenderModule.runBlenderScene !== "function"
      || typeof blenderModule.runPythonScene !== "function" || typeof viewerModule.createScenePreview !== "function"
      || typeof inputModule.loadExampleInputs !== "function" || typeof capabilityModule.checkBlenderCapability !== "function") {
      throw new Error("A local playground module is missing its required entry point.");
    }
    compileRust = compilerModule.compileRust;
    runBlenderScene = blenderModule.runBlenderScene;
    runPythonScene = blenderModule.runPythonScene;
    createScenePreview = viewerModule.createScenePreview;
    const previewHost = $("#preview-host");
    if (glbHost.parentNode !== previewHost) previewHost.append(glbHost);
    preview = createScenePreview(glbHost);
    const isolation = checkIsolation();
    const [inputs, capability] = await Promise.all([
      inputModule.loadExampleInputs({ onProgress: record => reportProgress(initialProgress, record) }),
      capabilityModule.checkBlenderCapability().catch(error => ({
        supported: false,
        code: "probe_error",
        reason: errorText(error, "Blender support check failed."),
      })),
      isolation,
    ]).then(values => [values[0], values[1]]);
    await loadExamples(inputs);
    guiCapabilitySupported = capability.supported === true;
    guiCapabilityReason = capabilityMessage(capability);
    if (capability.supported !== true) appendDiagnostic("blender", `[Blender UI capability] ${capability.code || "unavailable"}: ${errorText(new Error(capability.reason), guiCapabilityReason)}`);
    checkBlenderCapability = capabilityModule.checkBlenderCapability;
    if (guiCapabilitySupported) {
      try {
        await loadGuiTransport();
      } catch (error) {
        guiAvailable = false;
        guiFailure = errorText(error, "The Blender GUI transport could not be loaded.");
        guiCapabilityReason = "Blender support passed; the editor could not load. GLB preview still works.";
        appendDiagnostic("blender", `[Blender UI transport error] ${guiFailure}`);
      }
    } else {
      guiAvailable = false;
      guiFailure = capability.reason || "WebGPU is unavailable in this browser.";
    }
    if (!window.crossOriginIsolated || typeof SharedArrayBuffer === "undefined") {
      throw new Error("This browser did not enable cross-origin isolation required by the playground.");
    }
    ready = true;
    updateGuiActions();
    setPhase("Ready", "ready");
    runtimeNote.textContent = "Ready. Compiler and Blender assets load only when you run source or start the editor.";
    if (guiAvailable && !previewModeExplicitlySelected) setPreviewMode("blender");
    else if (!guiAvailable) setPreviewMode("glb");
    updateEditorLanguageLabels();
  } catch (error) {
    ready = false;
    select.disabled = examples.length === 0;
    setPhase("Unavailable", "error");
    runtimeNote.textContent = "The BLR demo is unavailable right now. Reload the page to retry.";
    setRunButton("Unavailable", true);
    appendDiagnostic("error", `[setup error] ${errorText(error, "The BLR demo could not finish preparing.")}`);
  } finally {
    clearProgress(initialProgress);
  }
}

editor.addEventListener("input", () => {
  const hadResult = hasRunResult;
  markResultStale();
  const withinLimit = sourceWithinLimit(editor.value);
  if (withinLimit) updateGutter();
  else {
    refreshHighlight();
    gutter.textContent = "…";
    runtimeNote.textContent = "Source exceeds the 256 KiB editor limit. Reduce it before running.";
  }
  if (withinLimit && ready && !activeRun) {
    runtimeNote.textContent = hadResult
      ? "Source changed. The viewport still shows the previous run; run again to update it."
      : `Draft updated. Press ${activeLanguage === "python" ? "Run Python" : "Run Rust"} when ready.`;
  }
  clearTimeout(draftTimer);
  updateDraftActionControls();
  draftTimer = window.setTimeout(saveDraft, 250);
});
window.addEventListener("pagehide", () => {
  clearTimeout(draftTimer);
  saveDraft();
});
editor.addEventListener("scroll", () => {
  gutter.scrollTop = editor.scrollTop;
  const highlight = $("#source-highlight");
  highlight.scrollTop = editor.scrollTop;
  highlight.scrollLeft = editor.scrollLeft;
});
if (typeof ResizeObserver !== "undefined") new ResizeObserver(refreshHighlight).observe(editor);
window.addEventListener("resize", refreshHighlight);
editor.addEventListener("keydown", (event) => {
  if (event.key === "Tab" && event.shiftKey && !event.ctrlKey && !event.metaKey && !event.altKey) {
    event.preventDefault();
    const previous = [select, languageSelect, entrypointSelect]
      .filter(control => control && !control.disabled && !control.hidden)
      .at(-1);
    previous?.focus();
  } else if (event.key === "Tab" && !event.ctrlKey && !event.metaKey && !event.altKey) {
    event.preventDefault();
    const start = editor.selectionStart;
    const end = editor.selectionEnd;
    editor.setRangeText("    ", start, end, "end");
    editor.dispatchEvent(new Event("input", { bubbles: true }));
  } else if (event.key === "Escape") {
    event.preventDefault();
    runButton.focus();
  } else if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
    event.preventDefault();
    void runCurrentSource();
  }
});
editor.addEventListener("beforeinput", (event) => {
  if (!event.inputType.startsWith("insert") || typeof event.data !== "string") return;
  const next = `${editor.value.slice(0, editor.selectionStart)}${event.data}${editor.value.slice(editor.selectionEnd)}`;
  if (new TextEncoder().encode(next).byteLength > MAX_SOURCE_BYTES) {
    event.preventDefault();
    runtimeNote.textContent = "Source limit is 256 KiB. This edit was not inserted; remove other text first.";
  }
});
editor.addEventListener("paste", (event) => {
  const pasted = event.clipboardData?.getData("text/plain");
  if (typeof pasted !== "string") return;
  const next = `${editor.value.slice(0, editor.selectionStart)}${pasted}${editor.value.slice(editor.selectionEnd)}`;
  if (!sourceWithinLimit(next)) {
    event.preventDefault();
    runtimeNote.textContent = "Source limit is 256 KiB. This paste was not inserted; remove other text first.";
  }
});
select.addEventListener("change", () => selectExample(select.value));
downloadDraftButton.addEventListener("click", downloadDraft);
loadDraftButton.addEventListener("click", () => draftFileInput.click());
draftFileInput.addEventListener("change", () => { void loadDraftFile(draftFileInput.files?.[0]); });
runButton.addEventListener("click", () => { void runCurrentSource(); });
cancelButton.addEventListener("click", cancelRun);
$("#mode-blender").addEventListener("click", () => setPreviewMode("blender", true));
$("#mode-glb").addEventListener("click", () => setPreviewMode("glb", true));
languageSelect.addEventListener("change", () => selectLanguage(languageSelect.value));
entrypointSelect.addEventListener("change", () => {
  if (activeLanguage !== "rust" || activeRun || (entrypointSelect.value !== "scene" && entrypointSelect.value !== "main")) {
    entrypointSelect.value = activeRustEntryPoint;
    return;
  }
  saveDraft();
  activeRustEntryPoint = entrypointSelect.value;
  saveDraft();
  updateEditorLanguageLabels();
  markResultStale();
});
startBlenderButton.addEventListener("click", () => { void startBlender(); });
snapshotGlbButton.addEventListener("click", () => { void snapshotBlenderScene(); });
clearGeneratedButton.addEventListener("click", () => { void clearGeneratedObjects(); });
closeBlenderButton.addEventListener("click", closeBlenderEditor);
fullscreenBlenderButton.addEventListener("click", () => { void toggleBlenderFullscreen(); });
document.addEventListener?.("fullscreenchange", updateGuiActions);
resetButton.addEventListener("click", () => {
  if (!activeExample || activeRun) return;
  clearTimeout(draftTimer);
  const key = draftKey(activeExample.id, activeLanguage);
  draftMemory.delete(key);
  if (activeLanguage === "rust") {
    protectedMalformedRustDrafts.delete(key);
    try { localStorage.removeItem(key); } catch {}
    try { localStorage.removeItem(legacyRustDraftKey(activeExample.id)); } catch {}
    activeRustEntryPoint = activeExample.rustEntryPoint;
  } else {
    try { localStorage.removeItem(key); } catch {}
  }
  editor.value = exampleSource(activeExample, activeLanguage);
  if (activeLanguage === "rust") rememberDraft(key, rustDraftRecord(editor.value, activeExample.rustEntryPoint));
  else draftMemory.set(key, editor.value);
  updateEditorLanguageLabels();
  updateGutter();
  updateDraftActionControls();
  $("#draft-status").textContent = `Example reset · ${activeExample.title} · ${activeLanguage === "python" ? "Python" : "Rust"}`;
  markResultStale();
  if (!hasRunResult) runtimeNote.textContent = "Example source restored. Your other example drafts are unchanged.";
  editor.focus();
});

$("#orbit-left").addEventListener("click", () => preview.orbit(-0.3));
$("#orbit-right").addEventListener("click", () => preview.orbit(0.3));
$("#zoom-in").addEventListener("click", () => preview.zoom(1.2));
$("#zoom-out").addEventListener("click", () => preview.zoom(1 / 1.2));
$("#pan-left").addEventListener("click", () => preview.pan(-0.15, 0));
$("#pan-right").addEventListener("click", () => preview.pan(0.15, 0));
$("#preview-reset").addEventListener("click", () => preview.reset());
$("#download-scene").addEventListener("click", () => preview.download());

// Keep the browser chrome on the demo kit's page background as the scheme changes.
function syncThemeColor() {
  const meta = document.querySelector('meta[name="theme-color"]');
  const background = document.documentElement
    && window.getComputedStyle?.(document.documentElement).getPropertyValue("--demo-bg").trim();
  if (meta && background) meta.setAttribute("content", background);
}
window.addEventListener("demo-theme", syncThemeColor);
syncThemeColor();

window.__blrPlayground = {
  get activeRun() { return activeRun?.id ?? null; },
  get ready() { return ready; },
  get guestBoundaryProof() { return lastGuestBoundaryProof; },
};
void prepare();
