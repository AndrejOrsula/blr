#!/usr/bin/env bash
#
# Run the `#[ignore]`d live `bpy` integration suite, ONE test per process.
#
# Why one process per test: an embedded `bpy` binds to a single OS thread for its
# whole lifetime, but Rust's libtest hands every `#[test]` a *fresh* thread. A
# multi-test binary executed under a single `cargo test -- --ignored` process
# therefore cannot pass once bpy has been initialised on the first test's thread.
# So every ignored test is invoked in its own `cargo test` process (a binary that
# holds a single ignored test simply runs one process).
#
# Test binaries are DISCOVERED from `crates/blr/tests/*.rs` — there is deliberately no
# hardcoded allow-list, so a newly added test file is covered automatically. A
# binary with no ignored tests (pure unit/smoke files) is skipped with a visible
# note. To make "no ignored tests" unambiguous (vs. a binary that failed to
# compile and enumerated nothing), all test binaries are compiled up front; a
# compile failure aborts the whole run before enumeration.
#
# Non-aborting triage variant: `run_live_tests.sh` stays the fail-fast gate; this
# script collects every failure instead of aborting on the first one, so a full
# triage pass can be done from one run.
set -uo pipefail

# Anchor to the repo root regardless of the caller's CWD.
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${REPO_ROOT}"

FAILED=()
PASSED=()

# Run every ignored test in test binary $2 of package $1, one process per test.
run_bin() {
  local pkg="$1" bin="$2"
  local names=()
  # Enumerate the ignored test names. `--list` lines look like `tests::foo: test`;
  # strip the trailing `: test` to get the exact filter. Compilation already
  # succeeded (see the up-front --no-run), so an empty list means the binary
  # genuinely has no ignored tests, not that it failed to build.
  # Capture `--list` output separately so its exit status is checked: this script has no
  # `set -e`, so an unchecked enumeration failure would otherwise fall through to the
  # empty-`names` branch and masquerade as "no ignored tests". The `if !` guard checks the
  # exit status explicitly so the failure is recorded instead of silently dropped.
  local list_output
  if ! list_output="$(cargo test -p "${pkg}" --features python --test "${bin}" -- --ignored --list 2>/dev/null)"; then
    echo "!! live suite: ${pkg}::${bin} — failed to enumerate ignored tests" >&2
    FAILED+=("${pkg}::${bin} (enumeration)")
    return 0
  fi
  mapfile -t names < <(printf '%s\n' "${list_output}" | sed -n 's/: test$//p')
  if [[ ${#names[@]} -eq 0 ]]; then
    echo "== live suite: ${pkg}::${bin} — no ignored tests, skipping =="
    return 0
  fi
  echo "== live suite: ${pkg}::${bin} (${#names[@]} ignored test(s), one process per test) =="
  for name in "${names[@]}"; do
    echo "-- ${bin}::${name}"
    if ! cargo test -p "${pkg}" --features python --test "${bin}" -- --ignored --exact "${name}"; then
      FAILED+=("${pkg}::${bin}::${name}")
    else
      PASSED+=("${pkg}::${bin}::${name}")
    fi
  done
}

# Compile every live test binary up front so an empty enumeration below can only
# mean "no ignored tests", never "failed to compile".
echo "== live suite: compiling all test binaries =="
if ! cargo test -p blr --features python --no-run; then
  echo "up-front compile failed (blr) — aborting before enumeration" >&2
  exit 1
fi
if ! cargo test -p blr_sys --features python --no-run; then
  echo "up-front compile failed (blr_sys) — aborting before enumeration" >&2
  exit 1
fi

# blr crate: discover and run every integration-test binary.
shopt -s nullglob
found_any=false
for path in crates/blr/tests/*.rs; do
  found_any=true
  bin="$(basename "${path}" .rs)"
  # physics_fluid is DISABLED on Blender 5.2: evaluating a Fluid Domain modifier triggers
  # Blender's internal mantaflow Python binding, which is broken in this release
  # (`'LevelsetGrid' object has no attribute 'setConst'`) and hard-crashes the process
  # (segfault, exit 139). Reproduced with pure `bpy` and no blr code involved — it is an
  # upstream Blender bug, not a blr defect. Re-enable when the mantaflow binding is fixed.
  if [[ "${bin}" == "physics_fluid" ]]; then
    echo "== live suite: blr::${bin} — SKIPPED (upstream Blender 5.2 mantaflow crash) =="
    continue
  fi
  run_bin blr "${bin}"
done
if [[ "${found_any}" != true ]]; then
  echo "ERROR: no test files found under crates/blr/tests/*.rs (wrong CWD or moved dir?)" >&2
  exit 1
fi

# blr_sys crate: discover and run every integration-test binary the same way as `blr`
# (the `runtime_bpy` generated-bindings-vs-real-`bpy` proof lives here, not in `blr`).
# The embed-nopie knob in `crates/blr_sys/build.rs` covers the whole package build, so any
# blr_sys live test links the same way; a host-only file (e.g. the drift test)
# enumerates no ignored tests and is skipped with a visible note.
found_any_sys=false
for path in crates/blr_sys/tests/*.rs; do
  found_any_sys=true
  bin="$(basename "${path}" .rs)"
  run_bin blr_sys "${bin}"
done
if [[ "${found_any_sys}" != true ]]; then
  echo "ERROR: no test files found under crates/blr_sys/tests/*.rs (wrong CWD or moved dir?)" >&2
  exit 1
fi

printf 'LIVE SUMMARY: %d passed, %d failed\n' "${#PASSED[@]}" "${#FAILED[@]}"
for t in "${FAILED[@]}"; do printf 'FAILED: %s\n' "$t"; done
exit "${#FAILED[@]}"
