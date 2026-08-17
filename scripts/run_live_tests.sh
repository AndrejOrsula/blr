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
# Quarantine: binaries listed in scripts/live_quarantine.txt (upstream-broken tests
# with a documented reason + reproduction) are skipped with a visible note; a stale
# quarantine entry is a HARD error (see scripts/live_quarantine.lib.sh).
#
# Usage: run_live_tests.sh [--only <test_binary>]...
#   --only  restrict the run to the named test binaries — for bounded local triage
#           ONLY. The Docker test stage and CI invoke this script UNFILTERED; the
#           unfiltered invocation is the gate.
#
# Any non-zero invocation aborts the whole run (and, in Docker, fails the build).
set -euo pipefail

# Anchor to the repo root regardless of the caller's CWD.
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${REPO_ROOT}"

# shellcheck source=scripts/live_quarantine.lib.sh
source "${REPO_ROOT}/scripts/live_quarantine.lib.sh"
blr_load_quarantine "${REPO_ROOT}"

ONLY=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    --only)
      [[ $# -ge 2 ]] || { echo "ERROR: --only requires a test-binary name" >&2; exit 2; }
      ONLY+=("$2")
      shift 2
      ;;
    *)
      echo "ERROR: unknown argument: $1 (usage: $0 [--only <test_binary>]...)" >&2
      exit 2
      ;;
  esac
done
if [[ ${#ONLY[@]} -gt 0 ]]; then
  echo "NOTE: --only filter active (${ONLY[*]}) — bounded triage run, NOT the full live gate."
fi
SELECTED_MATCHED=0

# Return 0 when $1 is covered by the --only filter (or no filter is active).
selected() {
  [[ ${#ONLY[@]} -eq 0 ]] && return 0
  local o
  for o in "${ONLY[@]}"; do
    [[ "${o}" == "$1" ]] && return 0
  done
  return 1
}

# Run every ignored test in test binary $2 of package $1, one process per test.
run_bin() {
  local pkg="$1" bin="$2"
  # `lib` selects the package unit-test target (ignored live tests under src/);
  # anything else is a tests/*.rs integration binary.
  local target=(--test "${bin}")
  [[ "${bin}" == "lib" ]] && target=(--lib)
  local names=()
  # Enumerate the ignored test names. `--list` lines look like `tests::foo: test`;
  # strip the trailing `: test` to get the exact filter. Compilation already
  # succeeded (see the up-front --no-run), so an empty list means the binary
  # genuinely has no ignored tests, not that it failed to build.
  # Capture `--list` output separately so its exit status is checked: inside a `< <(...)`
  # process substitution the status escapes `set -e`, so a post-compile enumeration failure
  # would masquerade as "no ignored tests". `if !` handles the failure without tripping `set -e`.
  local list_output
  if ! list_output="$(cargo test -p "${pkg}" --features python "${target[@]}" -- --ignored --list 2>/dev/null)"; then
    echo "!! live suite: ${pkg}::${bin} — failed to enumerate ignored tests" >&2
    return 1
  fi
  mapfile -t names < <(printf '%s\n' "${list_output}" | sed -n 's/: test$//p')
  if [[ ${#names[@]} -eq 0 ]]; then
    echo "== live suite: ${pkg}::${bin} — no ignored tests, skipping =="
    return 0
  fi
  echo "== live suite: ${pkg}::${bin} (${#names[@]} ignored test(s), one process per test) =="
  for name in "${names[@]}"; do
    echo "-- ${bin}::${name}"
    cargo test -p "${pkg}" --features python "${target[@]}" -- --ignored --exact "${name}"
  done
}

# Compile every live test binary up front so an empty enumeration below can only
# mean "no ignored tests", never "failed to compile".
echo "== live suite: compiling all test binaries =="
cargo test -p blr --features python --no-run
cargo test -p blr_sys --features python --no-run

# blr crate: discover and run every integration-test binary.
shopt -s nullglob
found_any=false
for path in crates/blr/tests/*.rs; do
  found_any=true
  bin="$(basename "${path}" .rs)"
  selected "${bin}" || continue
  SELECTED_MATCHED=$((SELECTED_MATCHED + 1))
  if blr_is_quarantined "${bin}"; then
    echo "== live suite: blr::${bin} — SKIPPED (quarantined; reason + upstream repro in scripts/live_quarantine.txt) =="
    continue
  fi
  run_bin blr "${bin}"
done
if [[ "${found_any}" != true ]]; then
  echo "ERROR: no test files found under crates/blr/tests/*.rs (wrong CWD or moved dir?)" >&2
  exit 1
fi

# Lib-target ignored tests (unit live tests under crates/blr/src) are invisible to the
# tests/*.rs discovery above; enumerate the package unit-test target explicitly.
if selected "lib"; then
  SELECTED_MATCHED=$((SELECTED_MATCHED + 1))
  run_bin blr lib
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
  selected "${bin}" || continue
  SELECTED_MATCHED=$((SELECTED_MATCHED + 1))
  if blr_is_quarantined "${bin}"; then
    echo "== live suite: blr_sys::${bin} — SKIPPED (quarantined; reason + upstream repro in scripts/live_quarantine.txt) =="
    continue
  fi
  run_bin blr_sys "${bin}"
done
if [[ "${found_any_sys}" != true ]]; then
  echo "ERROR: no test files found under crates/blr_sys/tests/*.rs (wrong CWD or moved dir?)" >&2
  exit 1
fi

if selected "lib"; then
  SELECTED_MATCHED=$((SELECTED_MATCHED + 1))
  run_bin blr_sys lib
fi

if [[ ${#ONLY[@]} -gt 0 && ${SELECTED_MATCHED} -eq 0 ]]; then
  echo "ERROR: --only filter (${ONLY[*]}) matched no test binary" >&2
  exit 1
fi

echo "== live suite: all ignored tests passed =="
