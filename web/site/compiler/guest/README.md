# Isolated WASI guest runner

`runner.js` exports `runGuest(wasmBytes, { signal, onOutput, timeoutMs })`. Each run validates the
module before dispatch to a fresh module Worker, then calls `terminate()` on completion, runtime
failure, abort, output-limit failure, or timeout. Timeout defaults to 10 seconds (1 to 60,000 ms);
`onOutput` receives `{ stream, text }` chunks.

A successful result contains `{ exitCode, stdout, stderr, imports, memoryEvidence, guestBoundary }`.
`imports` lists the module's WASI imports. `memoryEvidence` includes declared initial/maximum pages
and instantiated memory bytes. `guestBoundary` reports the imports, declared memory maximum,
`preopens: 0`, and Worker termination and reason. Runtime errors reject; timeout and abort reject
with `TimeoutError` or `AbortError` and include `error.guestBoundary`.

Modules may be 16 MiB maximum and must define exactly one unshared wasm32 memory with an explicit
maximum of at most 256 MiB and at most one bounded table of at most 262,144 elements. Imported
memory/table/global values, custom host modules, WASI path operations, descriptor allocation,
resize, renumber and positioned writes, sockets, shared memory,
memory64, unbounded memory/table declarations and unknown WASI functions are rejected before
instantiation. The allowlist supports the WASI preview1 functions used by the pinned Rust toolchain;
each guest receives only empty read-only stdin and write-only stdout/stderr. No directory is
preopened. Guest code has no direct JavaScript host reference. Output is capped at 512 KiB total and
256 KiB per line, checked before the shim copies guest memory into host buffers.

Guest linear memory is capped at 256 MiB; the table limit is 262,144 elements. Browser APIs set no
per-Worker memory quota, so engine and Worker overhead is outside this bound. Worker termination and
editor capability separation do not protect the operating system from WebAssembly engine
vulnerabilities.

The adapter uses vendored `@bjorn3/browser_wasi_shim` v0.4.2 from
`../browser-wasi-shim/`, a subset implementation of WASI preview1. It supplies no filesystem
preopen and filters imports before they reach the shim. Exact MIT and Apache-2.0 licenses sit beside
the package and in the compiler notices. Fixture sources, prebuilt test guests and policy tests live
in [../../../tests/guest/](../../../tests/guest/).

Run guests in browser Workers. Native WASI execution does not prove browser isolation. Browser
acceptance imports `runGuest` for guest-boundary cases and checks Worker creation and termination.
Native fixtures check the binaries, not browser behavior.
