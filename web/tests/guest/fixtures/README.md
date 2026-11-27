# Browser guest fixtures

These Rust fixtures compile to `wasm32-wasip1`; `browser-test.mjs` runs them in a browser Worker.
The panic fixture uses `panic=abort`. Its hook writes `BLR_WASI_PANIC=expected` to stderr before
the runner reports `guest failed: unreachable`. The test requires both messages. Other fixtures
check total output and line limits.

The 150 ms timeout starts after synchronous preflight and Worker construction. It may expire while
Wasm loads or compiles, before `infinite.wasm` begins its loop.

Build the regular fixtures with Rust 1.99.0 (`b940084d7`) and target `wasm32-wasip1`:

```sh
rustc --edition=2021 --target wasm32-wasip1 -C panic=abort \
  -C link-arg=--max-memory=268435456 -C strip=debuginfo \
  <fixture>.rs -o ../wasm/<fixture>.wasm
```

`-C strip=debuginfo` removes debug sections. The `panic.wasm` replacement uses the pinned browser
compiler `rustc 1.83.0-dev` and sysroot, with `--remap-path-prefix=/src=blr-fixture`; this keeps the
source path in its panic message independent of the build workspace. The trap and stderr marker remain
unchanged.

Fixture SHA-256 values:

| Fixture | SHA-256 |
| --- | --- |
| `infinite.wasm` | `f072678a3100f6e2370be3d00e741b05e2aa631cc2f18c93b62b6f88aeab19d8` |
| `line_limit.wasm` | `fe96fc6e8a6905dc5911708b523fff36dfbbfbd59c6f781e86044a83916bfd74` |
| `output_limit.wasm` | `14b7d667a1133056fa704859b17f876520d63812a12a4d7a21ca701b87016ec9` |
| `panic.wasm` | `2ee867fea761708da18a01a9145b2bfdee04fd90769c78db6024165731e97fea` |
| `proc_exit.wasm` | `3ddd669f815ade3a5c9396aa2e2f198e3b83118d7eaee44f14db5a8df6aba478` |
| `stdout.wasm` | `c5fd80ca60d629e38784d4d14f88b9a16ab80d425437d737279f9a3ea9513a10` |
