# Direct browser WASI compiler host

Call `runWasiTool` to run a standalone WASI command module in a fresh module Worker. A coordinator
owns the in-memory filesystem and `@bjorn3/browser_wasi_shim` 0.4.2 descriptor table. The compiler
and child Workers make synchronous WASI calls through a `SharedArrayBuffer` RPC slot.
`wasi.thread-spawn` starts a child Worker with the same module and shared memory.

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

Input keys are root-relative virtual paths with no empty, `.` or `..` components. `/` is the only
preopen. Stdin is empty. Network, environment variables, host filesystem, and other host imports
are unavailable. The tool exports `_start`. Rust thread modules also export `wasi_thread_start`.
Imported `env.memory` defaults to 399 initial and 16,384 maximum 64-KiB pages (inspected Rust
compiler values); callers may override within bounds. Internal memory follows its module
declaration. Shared memory requires COOP/COEP cross-origin isolation.

Limits: 16 child Workers, 256 MiB per file, 512 MiB aggregate input/output, 128 arguments, 2 MiB
captured stdout/stderr, and 600,000 ms per run (180,000 ms default). Abort, timeout, child trap, or
`proc_exit` terminates every Worker; normal child return ends only that child. Filesystem errors
return `ERRNO_IO` with bounded stderr. Page options affect only imported `env.memory`.

The compiler asset is trusted toolchain input. Worker isolation and capability restrictions limit
browser access, but do not secure the browser against arbitrary compiler modules, which can consume
substantial CPU and shared memory until timeout or Worker termination.
