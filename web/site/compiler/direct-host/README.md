# Direct browser WASI compiler host

`runWasiTool` runs one standalone WASI command module in a fresh module Worker. The coordinator owns one in-memory filesystem and the `@bjorn3/browser_wasi_shim` 0.4.2 descriptor table. Compiler and child workers make synchronous WASI calls through a `SharedArrayBuffer` RPC slot; the coordinator executes those calls against shared Wasm memory and its one filesystem. `wasi.thread-spawn` creates a real child Worker that instantiates the same module with the same shared memory and calls `wasi_thread_start(tid, arg)`.

```js
import { runWasiTool } from "./index.js";

const result = await runWasiTool({
  moduleBytes: rustcWasm,
  args: ["rustc", "--version"],
  files: { "sysroot/lib/rustlib/...": sysrootBytes, "src/main.rs": sourceBytes },
  signal: abortController.signal,
  timeoutMs: 180_000,
  onOutput: ({ stream, text }) => console.log(stream, text),
  onTrace: (call) => traceRing.push(call), // optional bounded diagnostic trace
});
// { exitCode, stdout, stderr, files }
```

Input file keys are root-relative virtual paths. Paths cannot contain empty, `.` or `..` components. The only preopen is `/`; stdin is empty. No network, environment variables, host filesystem, or other host imports are provided. The tool module must export `_start`, and Rust thread modules must export `wasi_thread_start`. Imported `env.memory` defaults to 399 initial and 16,384 maximum 64-KiB pages, matching the inspected Rust compiler module; callers may override those bounded page values. Modules with internally defined memory use that declaration. Require COOP/COEP cross-origin isolation so `SharedArrayBuffer` and shared Wasm memory work.

The host caps concurrent child workers at 16, each virtual file at 256 MiB, aggregate input and output files at 512 MiB, arguments at 128, captured stdout/stderr at 2 MiB, and a run at 600,000 ms. The default timeout is 180,000 ms. Abort, timeout, a child trap, or `proc_exit` terminates all workers. A child returning normally only ends that child. Filesystem errors return `ERRNO_IO` and add a bounded host diagnostic to stderr. `memory` page options apply only when the tool imports `env.memory`; modules with an internal memory use that module's declared shared memory.

The compiler asset is trusted toolchain input. This host is not a security boundary for arbitrary compiler modules: its worker isolation and capability restrictions limit browser access, but compiler code can consume substantial CPU and shared memory until timeout or worker termination.
