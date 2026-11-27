# Isolated WASI guest runner

`runner.js` exports `runGuest(wasmBytes, { signal, onOutput, timeoutMs })`. It validates each
module, starts it in a fresh module Worker, and terminates that Worker when the run ends, fails,
is aborted, exceeds its output limit, or times out. The default timeout is 10 seconds; allowed
values are 1–60,000 ms. `onOutput` receives `{ stream, text }` chunks.

A successful result contains `{ exitCode, stdout, stderr, imports, memoryEvidence, guestBoundary }`.
`imports` lists WASI imports. `memoryEvidence` reports declared initial and maximum pages and
instantiated bytes. `guestBoundary` reports imports, the declared memory maximum, `preopens: 0`,
and Worker termination details. Runtime errors reject the promise. Timeout and abort reject with
`TimeoutError` or `AbortError` and include `error.guestBoundary`.

Modules may be up to 16 MiB. Each must declare exactly one unshared wasm32 memory with an explicit
maximum no greater than 256 MiB, and at most one bounded table of 262,144 elements. The runner
rejects imported memory, tables or globals; custom host modules; WASI path operations and descriptor
allocation, resize, renumber or positioned writes; sockets; shared memory; memory64; unbounded
memory or tables; and unknown WASI functions before instantiation. Its allowlist supports the
WASI preview1 functions used by the pinned Rust toolchain.

Guests receive empty read-only stdin and write-only stdout and stderr. No directory is preopened,
and guest code has no direct JavaScript host reference. Output is limited to 512 KiB total and
256 KiB per line, checked before guest memory is copied into host buffers. Browser APIs set no
per-Worker memory quota, so engine and Worker overhead are outside this limit. Worker termination
and capability separation do not protect the operating system from WebAssembly engine flaws.

The adapter uses vendored `@bjorn3/browser_wasi_shim` v0.4.2 from `../browser-wasi-shim/`, a
subset implementation of WASI preview1. It provides no filesystem preopen; the adapter filters
imports before they reach it. MIT and Apache-2.0 license files are beside the package and in the
compiler notices. Fixture sources, prebuilt test guests and policy tests live in
[../../../tests/guest/](../../../tests/guest/).

Run guests in browser Workers. Native WASI execution does not prove browser isolation. Browser tests
import `runGuest` for guest-boundary cases and check Worker creation and termination.
Native fixtures test the binaries, not browser behavior.
