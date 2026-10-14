# Browser guest fixtures

These `wasm/` binaries are genuine Rust `wasm32-wasip1` outputs. They are compiled natively only
to produce repeatable fixtures, then executed in the actual browser Worker by `browser-test.mjs`.
This is browser execution evidence for the runner, not proof that Rubrc compiled these fixtures.
The panic fixture is built with `panic=abort`; its panic hook emits `BLR_WASI_PANIC=expected` on
stderr before the trap reaches the runner as `guest failed: unreachable`. The browser oracle
requires both the marker and trap. The output-limit and line-limit fixtures have separate expected
diagnostics and cannot satisfy each other's oracles.

The 150 ms timeout starts after synchronous preflight and Worker construction, while the Worker
module may still be loading and compiling guest Wasm. A timeout while running `infinite.wasm`
proves bounded timeout termination, but does not prove that its loop began before the deadline.

Build each fixture with Rust 1.99.0 (`b940084d7`, target `wasm32-wasip1`) using:

```sh
rustc --edition=2021 --target wasm32-wasip1 -C panic=abort \
  -C link-arg=--max-memory=268435456 <fixture>.rs -o ../wasm/<fixture>.wasm
```

Fixture SHA-256 values:

| Fixture | SHA-256 |
| --- | --- |
| `infinite.wasm` | `f072678a3100f6e2370be3d00e741b05e2aa631cc2f18c93b62b6f88aeab19d8` |
| `line_limit.wasm` | `fe96fc6e8a6905dc5911708b523fff36dfbbfbd59c6f781e86044a83916bfd74` |
| `output_limit.wasm` | `14b7d667a1133056fa704859b17f876520d63812a12a4d7a21ca701b87016ec9` |
| `panic.wasm` | `2ee867fea761708da18a01a9145b2bfdee04fd90769c78db6024165731e97fea` |
| `proc_exit.wasm` | `3ddd669f815ade3a5c9396aa2e2f198e3b83118d7eaee44f14db5a8df6aba478` |
| `stdout.wasm` | `c5fd80ca60d629e38784d4d14f88b9a16ab80d425437d737279f9a3ea9513a10` |
