#!/usr/bin/env bash
# Run the `#[ignore]`d live `bpy` integration suite.
#
# Test binaries come from `crates/blr/tests/*.rs`, so new files are included.
# Binaries without ignored tests are reported and skipped. All binaries compile
# before enumeration, so compile failures cannot look like empty tests. The
# unfiltered run requires runnable tests and enforces `scripts/live_test_baseline.txt`.
#
# Quarantine: binaries listed in scripts/live_quarantine.txt (upstream-broken tests
# with a documented reason + reproduction) are skipped with a visible note; a stale
# quarantine entry is a HARD error (see scripts/live_quarantine.lib.sh).
#
# Usage: run_live_tests.sh [--only <test_binary>]...
#   --only  restrict to named binaries for local triage. Docker and CI run unfiltered.
#   BLR_LIVE_TEST_TIMEOUT_SECONDS sets the per-test deadline (default 300s).
#           Up-front compilation and test enumeration are outside this deadline.
#   BLR_LIVE_TEST_JOBS sets concurrent single-test processes (default 1). Each gets
#           one Blender process and a private TMPDIR. Parallel runs share host cores;
#           Blender sizes task pools to hardware threads. Keep physics_* bakes at or
#
# Every test prints one `== live result:` line with its outcome, raw status, wall time
# and peak RSS (see scripts/live_runner.lib.sh; peak RSS reads `unavailable` when
# PYO3_PYTHON cannot run the stdlib measurement helper).
#
# After a failure, let running tests finish within their deadlines. Return the first failure status.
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

# Validate timeout and concurrency settings and require GNU timeout before Cargo runs.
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
  echo "NOTE: --only filter active (${ONLY[*]}) — running only the named test binaries."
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
  # Capture the list before stripping the `: test` suffix. Process substitution hides
  # failures from `set -e`.
  local list_output
  local list_status
  if list_output="$(cargo test --locked -p "${pkg}" --features python "${target[@]}" -- --ignored --list 2>/dev/null)"; then
    :
  else
    list_status=$?
    echo "!! live suite: ${pkg}::${bin} — failed to enumerate ignored tests" >&2
    return "${list_status}"
  fi
  # Check the parser status before passing its output to mapfile.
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

echo "== live suite: compiling all test binaries =="
cargo test --locked -p blr --features python --no-run
cargo test --locked -p blr_sys --features python --no-run

# Discover each integration-test binary in `blr`.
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

# Unit tests under `crates/blr/src` need explicit `--lib` discovery.
if selected "lib"; then
  SELECTED_MATCHED=$((SELECTED_MATCHED + 1))
  run_bin blr lib false || blr_live_abort $?
fi

# The blr_sys build applies embed-nopie to all its live tests, including runtime_bpy.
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
