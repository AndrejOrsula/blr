# Isolated WASI guest runner

`runner.js` exports `runGuest(wasmBytes, { signal, onOutput, timeoutMs })`. It creates a fresh
module Worker for each run, validates the actual module before dispatch, and calls `terminate()`
on every completion, runtime failure, abort, output-limit failure, or timeout. The default timeout
is 10 seconds; callers can select 1–60,000 ms. `onOutput` receives `{ stream, text }` chunks.

A successful result contains `{ exitCode, stdout, stderr, imports, memoryEvidence, guestBoundary }`.
`imports` comes from the module's WASI import section. `memoryEvidence` includes the declared initial
and maximum pages and actual instantiated memory bytes. `guestBoundary` reports those imports,
the actual declared memory maximum, `preopens: 0`, Worker termination and its reason. Runtime
errors reject; timeout and abort reject with names `TimeoutError` and `AbortError` respectively and
carry `error.guestBoundary`.

The module is limited to 16 MiB. It must define exactly one unshared wasm32 memory with an explicit
maximum of at most 256 MiB, and at most one bounded table of at most 262,144 elements. Imported
memory/table/global values, custom host modules, WASI path operations, descriptor allocation,
resize, renumber and positioned writes, sockets, shared memory,
memory64, unbounded memory/table declarations and unknown WASI functions are rejected before
instantiation. The allowlist supports the WASI preview1 functions used by the pinned Rust toolchain;
each guest receives only empty read-only stdin and write-only stdout/stderr. No directory is
preopened. Guest code has no direct JavaScript host reference. Output is capped at 512 KiB total and
256 KiB per line, checked before the shim copies guest memory into host buffers.

The 256 MiB ceiling bounds the guest's WebAssembly linear memory, with a separate 262,144-element
table ceiling. Browser APIs do not expose a per-Worker process-memory quota, so engine and Worker
runtime overhead is outside this linear-memory bound. A Worker provides prompt termination and
capability separation from the editor, not an operating-system sandbox against a WebAssembly engine
vulnerability.

The adapter uses the vendored `@bjorn3/browser_wasi_shim` v0.4.2 distribution at
`../browser-wasi-shim/`. Its own source notes that it implements only a subset of WASI preview1.
The runner supplies no filesystem preopen and filters module imports before they reach the shim.
The package is dual MIT/Apache-2.0; its exact license texts are adjacent as `LICENSE-MIT` and
`LICENSE-APACHE`, and the compiler notice directory retains the same texts. Test fixture sources,
prebuilt test guests and browser-independent policy tests live in [../../../tests/guest/](../../../tests/guest/).

Run these modules only in a browser Worker. A native WASI process is not browser-isolation
evidence. The browser acceptance harness imports `runGuest` directly for guest-boundary cases
(`web/tests/browser/acceptance.mjs`) and verifies that the Worker script was created and
terminated. The `tests/` directory has
native WASI fixture sources and browser-independent policy tests; native fixture execution proves
the test binary only, never browser execution.
