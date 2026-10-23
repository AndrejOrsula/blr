#!/usr/bin/env bash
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
# binary with no ignored tests (pure unit/smoke files) is reported with a visible
# note. To make "no ignored tests" unambiguous (vs. a binary that failed to
# compile and enumerated nothing), all test binaries are compiled up front; a
# compile failure aborts the whole run before enumeration. The run fails closed
# when no ignored test is runnable, and the unfiltered gate enforces the versioned
# lower bound in `scripts/live_test_baseline.txt`.
#
# Quarantine: binaries listed in scripts/live_quarantine.txt (upstream-broken tests
# with a documented reason + reproduction) are skipped with a visible note; a stale
# quarantine entry is a HARD error (see scripts/live_quarantine.lib.sh).
#
# Usage: run_live_tests.sh [--only <test_binary>]...
#   --only  restrict the run to the named test binaries — for bounded local triage
#           ONLY. The Docker test stage and CI invoke this script UNFILTERED; the
#           unfiltered invocation is the gate.
#   BLR_LIVE_TEST_TIMEOUT_SECONDS sets the per-test deadline (default 300s).
#           Up-front compilation and test enumeration are outside this deadline.
#   BLR_LIVE_TEST_JOBS sets how many single-test processes may run at once (default 1,
#           validated like the deadline). Each process still runs one test with one
#           Blender and its own private TMPDIR; with N>1 each test's output is printed
#           as one block when it finishes. Parallel runs share the host's cores: each
#           Blender sizes its task pool to every hardware thread, so the physics_*
#           bake tests are the oversubscription watch list (4 is the documented
#
# Every test prints one `== live result:` line with its outcome, raw status, wall time
# and peak RSS (see scripts/live_runner.lib.sh; peak RSS reads `unavailable` when
# PYO3_PYTHON cannot run the stdlib measurement helper).
#
# Any non-zero invocation aborts the whole run (and, in Docker, fails the build). With
# BLR_LIVE_TEST_JOBS>1 no test starts after the first observed failure; tests already
# in flight finish within their own deadline and are reported, then the run exits with
# the first failure's raw status.
set -euo pipefail

# Anchor to the repo root regardless of the caller's CWD.
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${REPO_ROOT}"

# shellcheck source=scripts/live_quarantine.lib.sh
source "${REPO_ROOT}/scripts/live_quarantine.lib.sh"
# shellcheck source=scripts/live_runner.lib.sh
source "${REPO_ROOT}/scripts/live_runner.lib.sh"
blr_load_quarantine "${REPO_ROOT}" || exit $?
blr_load_live_baseline "${REPO_ROOT}" || exit $?

# Validate BLR_LIVE_TEST_TIMEOUT_SECONDS and BLR_LIVE_TEST_JOBS and require GNU timeout
# before any Cargo invocation; fail-fast mode stops starting tests after a failure.
blr_live_init true || exit $?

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
blr_validate_only_filters "${REPO_ROOT}" "${ONLY[@]}" || exit $?
if [[ ${#ONLY[@]} -gt 0 ]]; then
  echo "NOTE: --only filter active (${ONLY[*]}) — bounded triage run, NOT the full live gate."
fi
SELECTED_MATCHED=0
DISCOVERED_COUNT=0
RUNNABLE_COUNT=0
QUARANTINED_COUNT=0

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
  local pkg="$1" bin="$2" quarantined="${3:-false}"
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
  # would masquerade as "no ignored tests". The explicit `if` handles the failure
  # without tripping `set -e` while retaining the command's raw status.
  local list_output
  local list_status
  if list_output="$(cargo test --locked -p "${pkg}" --features python "${target[@]}" -- --ignored --list 2>/dev/null)"; then
    :
  else
    list_status=$?
    echo "!! live suite: ${pkg}::${bin} — failed to enumerate ignored tests" >&2
    return "${list_status}"
  fi
  # Parse the enumerated output separately so a parser failure cannot disappear inside
  # mapfile's process substitution. The live gate must fail closed on either cargo or sed.
  local names_output
  local names_status
  if names_output="$(printf '%s\n' "${list_output}" | sed -n 's/: test$//p')"; then
    :
  else
    names_status=$?
    echo "!! live suite: ${pkg}::${bin} — failed to parse ignored-test enumeration" >&2
    return "${names_status}"
  fi
  if [[ -n "${names_output}" ]]; then
    mapfile -t names <<<"${names_output}"
  else
    names=()
  fi
  if [[ ${#names[@]} -eq 0 ]]; then
    if [[ "${quarantined}" == true ]]; then
      echo "ERROR: ${pkg}::${bin} is quarantined but has no ignored tests" >&2
      return 1
    fi
    echo "== live suite: ${pkg}::${bin} — no ignored tests, skipping =="
    return 0
  fi
  DISCOVERED_COUNT=$((DISCOVERED_COUNT + ${#names[@]}))
  if [[ "${quarantined}" == true ]]; then
    QUARANTINED_COUNT=$((QUARANTINED_COUNT + ${#names[@]}))
    echo "== live suite: ${pkg}::${bin} — SKIPPED (quarantined; reason + upstream repro in scripts/live_quarantine.txt) =="
    return 0
  fi
  RUNNABLE_COUNT=$((RUNNABLE_COUNT + ${#names[@]}))
  echo "== live suite: ${pkg}::${bin} (${#names[@]} ignored test(s), one process per test) =="
  for name in "${names[@]}"; do
    # The shared invocation applies the deadline, private TMPDIR, measurements and
    # BLR_LIVE_TEST_JOBS scheduling; it returns the first failure's raw status.
    if blr_live_test "${pkg}" "${bin}" "${name}" -- \
      cargo test --locked -p "${pkg}" --features python "${target[@]}" -- --ignored --exact "${name}" --nocapture; then
      :
    else
      return $?
    fi
  done
}

# Compile every live test binary up front so an empty enumeration below can only
# mean "no ignored tests", never "failed to compile".
echo "== live suite: compiling all test binaries =="
cargo test --locked -p blr --features python --no-run
cargo test --locked -p blr_sys --features python --no-run

# blr crate: discover and run every integration-test binary.
shopt -s nullglob
found_any=false
for path in crates/blr/tests/*.rs; do
  found_any=true
  bin="$(basename "${path}" .rs)"
  selected "${bin}" || continue
  SELECTED_MATCHED=$((SELECTED_MATCHED + 1))
  if blr_is_quarantined "${bin}"; then
    run_bin blr "${bin}" true || blr_live_abort $?
  else
    run_bin blr "${bin}" false || blr_live_abort $?
  fi
done
if [[ "${found_any}" != true ]]; then
  echo "ERROR: no test files found under crates/blr/tests/*.rs (wrong CWD or moved dir?)" >&2
  exit 1
fi

# Lib-target ignored tests (unit live tests under crates/blr/src) are invisible to the
# tests/*.rs discovery above; enumerate the package unit-test target explicitly.
if selected "lib"; then
  SELECTED_MATCHED=$((SELECTED_MATCHED + 1))
  run_bin blr lib false || blr_live_abort $?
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
    run_bin blr_sys "${bin}" true || blr_live_abort $?
  else
    run_bin blr_sys "${bin}" false || blr_live_abort $?
  fi
done
if [[ "${found_any_sys}" != true ]]; then
  echo "ERROR: no test files found under crates/blr_sys/tests/*.rs (wrong CWD or moved dir?)" >&2
  exit 1
fi

if selected "lib"; then
  SELECTED_MATCHED=$((SELECTED_MATCHED + 1))
  run_bin blr_sys lib false || blr_live_abort $?
fi

# Collect every in-flight test (BLR_LIVE_TEST_JOBS>1) before judging the inventory.
blr_live_wait_all || exit $?

if [[ ${#ONLY[@]} -gt 0 && ${SELECTED_MATCHED} -eq 0 ]]; then
  echo "ERROR: --only filter (${ONLY[*]}) matched no test binary" >&2
  exit 1
fi

if [[ "${RUNNABLE_COUNT}" -eq 0 ]]; then
  echo "ERROR: live suite discovered ${DISCOVERED_COUNT} ignored test(s), none runnable" >&2
  exit 1
fi
if [[ ${#ONLY[@]} -eq 0 && "${RUNNABLE_COUNT}" -lt "${BLR_LIVE_MIN_RUNNABLE_TESTS}" ]]; then
  echo "ERROR: live suite found ${RUNNABLE_COUNT} runnable ignored test(s), below the versioned minimum ${BLR_LIVE_MIN_RUNNABLE_TESTS} (scripts/live_test_baseline.txt)" >&2
  exit 1
fi

echo "== live suite: all ignored tests passed =="
