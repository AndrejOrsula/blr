#!/usr/bin/env bash
#
# Run the `#[ignore]`d live `bpy` integration suite, ONE test per process.
#
# Why one process per test: an embedded `bpy` binds to a single OS thread for its
# whole lifetime, but Rust's libtest hands every `#[test]` a *fresh* thread. A
# multi-test binary executed under a single `cargo test -- --ignored` process
# therefore cannot pass once bpy has been initialised on the first test's thread.
# So each ignored test is invoked in its own `cargo test` process.
#
# Single-test binaries hold exactly one ignored test each, so the whole file is run
# directly with `--ignored`. Multi-test binaries are enumerated with
# `--ignored --list` (libtest prints `path::to::test: test`) and each name is run
# with `--exact` in a separate process.
#
# Any non-zero invocation aborts the whole run (and, in Docker, fails the build).
set -euo pipefail

# One ignored test per file — run the whole binary.
SINGLE_TEST_BINS=(blr compositor curve node_group render_pipeline)
# Several ignored tests per file — run one process per test name.
MULTI_TEST_BINS=(bmesh modcon nodes shader)

for bin in "${SINGLE_TEST_BINS[@]}"; do
  echo "== live suite: ${bin} (single test) =="
  cargo test -p blr --features python --test "${bin}" -- --ignored
done

for bin in "${MULTI_TEST_BINS[@]}"; do
  echo "== live suite: ${bin} (one process per test) =="
  # Enumerate the ignored test names. `--list` output lines look like
  # `tests::foo: test`; strip the trailing `: test` to get the exact filter.
  mapfile -t names < <(
    cargo test -p blr --features python --test "${bin}" -- --ignored --list 2>/dev/null \
      | sed -n 's/: test$//p'
  )
  if [[ ${#names[@]} -eq 0 ]]; then
    echo "ERROR: no ignored tests enumerated for '${bin}' (broken --list parse?)" >&2
    exit 1
  fi
  for name in "${names[@]}"; do
    echo "-- ${bin}::${name}"
    cargo test -p blr --features python --test "${bin}" -- --ignored --exact "${name}"
  done
done

# The `blr_sys` generated-bindings-vs-real-`bpy` proof (`runtime_bpy`). It lives in the
# `blr_sys` package (not `blr`), and it is the one live target the embed-nopie knob in
# `blr_sys/build.rs` already covers. Enumerated the same way (one process per test) so it
# stays correct if more ignored tests are added there.
echo "== live suite: blr_sys runtime_bpy (one process per test) =="
mapfile -t rb_names < <(
  cargo test -p blr_sys --features python --test runtime_bpy -- --ignored --list 2>/dev/null \
    | sed -n 's/: test$//p'
)
if [[ ${#rb_names[@]} -eq 0 ]]; then
  echo "ERROR: no ignored tests enumerated for 'blr_sys runtime_bpy' (broken --list parse?)" >&2
  exit 1
fi
for name in "${rb_names[@]}"; do
  echo "-- runtime_bpy::${name}"
  cargo test -p blr_sys --features python --test runtime_bpy -- --ignored --exact "${name}"
done

echo "== live suite: all ignored tests passed =="
