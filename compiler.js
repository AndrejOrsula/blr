import { runWasiTool } from "./compiler/direct-host/index.js?blr_app=0d1793661b4080940d2dc6982dad267747212864dd9a78ada4774d884568cff5";
import { runGuest } from "./compiler/guest/runner.js?blr_app=0d1793661b4080940d2dc6982dad267747212864dd9a78ada4774d884568cff5";
import { notifyProgress } from "./compiler/asset-loading.js?blr_app=0d1793661b4080940d2dc6982dad267747212864dd9a78ada4774d884568cff5";
import { loadExampleInputs, loadPinnedInputs, PINNED_TOOLCHAIN } from "./compiler-inputs.js?blr_app=0d1793661b4080940d2dc6982dad267747212864dd9a78ada4774d884568cff5";

const MAX_SOURCE_BYTES = 256 * 1024;
const MAX_OUTPUT_CHARS = 512 * 1024;
const COMPILER_TIMEOUT_MS = 180_000;
const GUEST_TIMEOUT_MS = 10_000;
const MAX_GUEST_MODULE_BYTES = 16 * 1024 * 1024;
const GUEST_MODULE_PATH = "/target/main.wasm";

function notifyStatus(onStatus, text) {
  try { onStatus?.(text); } catch {}
}

function emitOutput(onOutput, capture, record) {
  if (!record || (record.stream !== "stdout" && record.stream !== "stderr") || typeof record.text !== "string") return;
  const remaining = MAX_OUTPUT_CHARS - capture[record.stream].length;
  if (remaining > 0) capture[record.stream] += record.text.slice(0, remaining);
  try { onOutput?.(record); } catch {}
}

function abortError() {
  return new DOMException("Rust compilation or guest run aborted", "AbortError");
}

function assertSource(source, signal) {
  if (signal?.aborted) throw abortError();
  if (typeof source !== "string") throw new TypeError("Rust source must be a string.");
  // UTF-8 needs at least one and at most three bytes per UTF-16 code unit, so only a source
  // between a third of the limit and the limit in code units needs its bytes measured.
  if (source.length > MAX_SOURCE_BYTES
    || (source.length * 3 > MAX_SOURCE_BYTES && new TextEncoder().encode(source).byteLength > MAX_SOURCE_BYTES)) {
    throw new RangeError(`Rust source exceeds ${MAX_SOURCE_BYTES} bytes.`);
  }
}

function isRustDiagnostic(output) {
  return /(?:^|\n)\s*(?:error(?:\[[A-Z0-9]+\])?:|aborting due to \d+ previous error)/m.test(output);
}

function compilerFailure(stdout, stderr, exitCode = 1) {
  return {
    ok: false,
    stage: "compile",
    exitCode,
    stdout,
    stderr,
    compilerVersion: PINNED_TOOLCHAIN.compilerVersion,
  };
}

const SCENE_RUNNER = `#[path = "main.rs"]
mod example;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let recipe = example::scene()?;
    blr::browser::submit(&recipe)?;
    Ok(())
}
`;

/**
 * Compile editable Rust locally to wasm32-wasip1, then run it in the separate bounded guest worker.
 * Results that reached the guest ("run" stage) report the compiled module's size as `wasmByteLength`.
 */
export async function compileRust(source, { entryPoint = "main", signal, onStatus, onProgress, onOutput, exampleInputs } = {}) {
  assertSource(source, signal);
  if (entryPoint !== "main" && entryPoint !== "scene") {
    throw new TypeError("Rust entrypoint must be 'main' or 'scene'.");
  }
  const compileCapture = { stdout: "", stderr: "" };
  notifyStatus(onStatus, "Loading pinned Rust compiler and wasm32-wasip1 standard library");
  const inputs = await loadPinnedInputs({ signal, onProgress, exampleInputs });
  if (signal?.aborted) throw abortError();
  const authoringLibrary = inputs.manifest.authoringLibrary;
  if (authoringLibrary.compilerVersion !== PINNED_TOOLCHAIN.compilerVersion
    || authoringLibrary.target !== PINNED_TOOLCHAIN.target
    || authoringLibrary.rustcAssetSha256 !== inputs.rustcAssetSha256
    || authoringLibrary.sysrootAssetSha256 !== inputs.sysrootAssetSha256) {
    throw new Error("Rust authoring library does not match the loaded pinned compiler and sysroot.");
  }
  if (signal?.aborted) throw abortError();
  notifyStatus(onStatus, "Compiling Rust against the verified browser blr library");
  const files = {
    ...inputs.sysrootFiles,
    "src/main.rs": new TextEncoder().encode(source),
    "src/blr_demo.rs": inputs.helper,
    "src/runner.rs": new TextEncoder().encode(SCENE_RUNNER),
    "target/libblr.rlib": inputs.library,
  };
  notifyStatus(onStatus, "Compiling Rust for wasm32-wasip1");
  notifyProgress(onProgress, { phase: "compile", asset: "user-source", state: "start", source: "work" });
  const inputPath = entryPoint === "scene" ? "/src/runner.rs" : "/src/main.rs";
  let built;
  try {
    built = await runWasiTool({
      moduleBytes: inputs.rustcBytes,
      args: [
        "rustc", inputPath, "--sysroot", "/sysroot", "--target", PINNED_TOOLCHAIN.target,
        "--edition=2021",
        "--extern", "blr=/target/libblr.rlib",
        "-Clinker=wasm-ld", "-C", "link-arg=--max-memory=268435456", "-o", GUEST_MODULE_PATH,
      ],
      files,
      // The host refuses to grow the guest module past its cap while the linker writes it.
      fileLimits: { [GUEST_MODULE_PATH]: MAX_GUEST_MODULE_BYTES },
      signal,
      timeoutMs: COMPILER_TIMEOUT_MS,
      memory: { initialPages: 399, maximumPages: 16384 },
      onProgress,
      onOutput: (record) => emitOutput(onOutput, compileCapture, record),
    });
  } catch (error) {
    const aborted = signal?.aborted || error?.name === "AbortError";
    notifyProgress(onProgress, {
      phase: "compile", asset: "user-source", state: aborted ? "cancelled" : "error", source: "work",
      error: aborted ? null : String(error?.message || error).slice(0, 1024),
    });
    if (aborted) throw abortError();
    const diagnostic = compileCapture.stderr + compileCapture.stdout;
    if (isRustDiagnostic(diagnostic)) {
      return {
        ok: false,
        stage: "compile",
        exitCode: 1,
        stdout: compileCapture.stdout,
        stderr: compileCapture.stderr,
        compilerVersion: PINNED_TOOLCHAIN.compilerVersion,
      };
    }
    throw error;
  }
  if (built.exitCode !== 0) {
    notifyProgress(onProgress, { phase: "compile", asset: "user-source", state: "error", source: "work", error: null });
    return compilerFailure(built.stdout, built.stderr, built.exitCode);
  }
  const wasmBytes = built.files[GUEST_MODULE_PATH];
  if (!(wasmBytes instanceof Uint8Array) || wasmBytes.byteLength === 0) {
    notifyProgress(onProgress, { phase: "compile", asset: "user-source", state: "error", source: "work", error: "compiler produced no module" });
    return {
      ok: false,
      stage: "compile",
      exitCode: 1,
      stdout: built.stdout,
      stderr: `${built.stderr}\nRust compiler did not produce the expected Wasm module.`.trim(),
      compilerVersion: PINNED_TOOLCHAIN.compilerVersion,
    };
  }
  if (wasmBytes.byteLength > MAX_GUEST_MODULE_BYTES) {
    notifyProgress(onProgress, { phase: "compile", asset: "user-source", state: "error", source: "work", error: "compiled guest exceeds module limit" });
    return {
      ok: false,
      stage: "compile",
      exitCode: 1,
      stdout: built.stdout,
      stderr: `Compiled guest exceeds ${MAX_GUEST_MODULE_BYTES} bytes.`,
      compilerVersion: PINNED_TOOLCHAIN.compilerVersion,
    };
  }
  notifyProgress(onProgress, { phase: "compile", asset: "user-source", state: "complete", source: "work" });
  if (signal?.aborted) throw abortError();
  const wasmByteLength = wasmBytes.byteLength;

  const guestCapture = { stdout: "", stderr: "" };
  notifyStatus(onStatus, "Running compiled Rust guest");
  notifyProgress(onProgress, { phase: "execute", asset: "rust-guest", state: "start", source: "work" });
  try {
    const guest = await runGuest(wasmBytes, {
      signal,
      timeoutMs: GUEST_TIMEOUT_MS,
      onOutput: (record) => emitOutput(onOutput, guestCapture, record),
    });
    notifyProgress(onProgress, { phase: "execute", asset: "rust-guest", state: "complete", source: "work" });
    return {
      ok: guest.exitCode === 0,
      stage: "run",
      exitCode: guest.exitCode,
      stdout: guest.stdout,
      stderr: guest.stderr,
      compilerVersion: PINNED_TOOLCHAIN.compilerVersion,
      guestBoundary: guest.guestBoundary,
      wasmByteLength,
    };
  } catch (error) {
    const aborted = signal?.aborted || error?.name === "AbortError";
    notifyProgress(onProgress, {
      phase: "execute", asset: "rust-guest", state: aborted ? "cancelled" : "error", source: "work",
      error: aborted ? null : String(error?.message || error).slice(0, 1024),
    });
    if (aborted) throw abortError();
    return {
      ok: false,
      stage: "run",
      exitCode: 1,
      stdout: guestCapture.stdout,
      stderr: `${guestCapture.stderr}${guestCapture.stderr ? "\n" : ""}${String(error?.message || error).slice(0, 2048)}`,
      compilerVersion: PINNED_TOOLCHAIN.compilerVersion,
      wasmByteLength,
      ...(error?.guestBoundary ? { guestBoundary: error.guestBoundary } : {}),
    };
  }
}

export { loadExampleInputs, PINNED_TOOLCHAIN };
