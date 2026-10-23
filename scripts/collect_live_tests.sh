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
# binary with no ignored tests (pure unit/smoke files) is reported with a visible
# note. To make "no ignored tests" unambiguous (vs. a binary that failed to
# compile and enumerated nothing), all test binaries are compiled up front; a
# compile failure aborts the whole run before enumeration. The run fails closed
# when no ignored test is runnable, and the unfiltered gate enforces the versioned
# lower bound in `scripts/live_test_baseline.txt`.
#
# Non-aborting triage variant: `run_live_tests.sh` stays the fail-fast gate; this
# script collects every failure instead of aborting on the first one, so a full
# triage pass can be done from one run. Its LIVE SUMMARY block reports per-test
# wall-time and peak RSS and a per-binary category breakdown.
#
# Each test runs through the same shared invocation as the gate
# (scripts/live_runner.lib.sh): the BLR_LIVE_TEST_TIMEOUT_SECONDS deadline (default
# 300s), a private TMPDIR per process, a `== live result:` line, and up to
# BLR_LIVE_TEST_JOBS concurrent single-test processes (default 1). A test that exceeds
# the deadline is recorded as a deadline failure and triage continues with the next
# test; the run still exits with the first failure's raw status.
#
# Quarantine: binaries listed in scripts/live_quarantine.txt (upstream-broken tests
# with a documented reason + reproduction) are skipped with a visible note; a stale
# quarantine entry is a HARD error (see scripts/live_quarantine.lib.sh).
#
# Usage: collect_live_tests.sh [--only <test_binary>]...
#   --only  restrict the run to the named test binaries (bounded triage; the full
#           unfiltered run remains the reference triage pass).
set -uo pipefail

# Awk arithmetic and printed evidence must share dot decimals.
export LC_ALL=C

# Anchor to the repo root regardless of the caller's CWD.
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${REPO_ROOT}" || exit $?

# shellcheck source=scripts/live_quarantine.lib.sh
source "${REPO_ROOT}/scripts/live_quarantine.lib.sh"
# shellcheck source=scripts/live_runner.lib.sh
source "${REPO_ROOT}/scripts/live_runner.lib.sh"
blr_load_quarantine "${REPO_ROOT}" || exit $?
blr_load_live_baseline "${REPO_ROOT}" || exit $?

# Same deadline, concurrency and measurement settings as the gate; triage mode never
# stops starting tests after a failure.
blr_live_init false || exit $?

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
  echo "NOTE: --only filter active (${ONLY[*]}) — bounded triage run, NOT the full live suite."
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

FAILED=()
PASSED=()
QUARANTINED=()
FIRST_FAILURE_STATUS=0
TIMINGS=() # "<seconds> <pkg>::<bin>::<test> <peak_rss>" rows for the timing table
# Per-binary category aggregation (insertion-ordered via BIN_ORDER).
declare -A BIN_SEEN=() BIN_PASS=() BIN_FAIL=() BIN_SECS=() BIN_DISCOVERED=() BIN_QUARANTINED=() BIN_STATUS=()
BIN_ORDER=()

bin_seen() {
  local key="$1"
  if [[ -z "${BIN_SEEN[${key}]:-}" ]]; then
    BIN_ORDER+=("${key}")
    BIN_SEEN[${key}]=1
    BIN_PASS[${key}]=0
    BIN_FAIL[${key}]=0
    BIN_SECS[${key}]=0
    BIN_DISCOVERED[${key}]=0
    BIN_QUARANTINED[${key}]=0
    BIN_STATUS[${key}]=unknown
  fi
}

record_failure() {
  local status="$1"
  if [[ "${FIRST_FAILURE_STATUS}" -eq 0 ]]; then
    FIRST_FAILURE_STATUS="${status}"
  fi
}

# Called by scripts/live_runner.lib.sh for every finished test, in completion order.
blr_live_on_result() {
  local pkg="$1" bin="$2" name="$3" test_status="$4" outcome="$5" dt="$6" rss="$7"
  local key="${pkg}::${bin}" label="${pkg}::${bin}::${name}" next_secs timing_status
  if [[ "${test_status}" -eq 0 ]]; then
    PASSED+=("${label}")
    BIN_PASS[${key}]=$((BIN_PASS[${key}] + 1))
  else
    if [[ "${outcome}" == deadline ]]; then
      FAILED+=("${label} (deadline exceeded after ${BLR_LIVE_TEST_TIMEOUT_SECONDS}s)")
    elif [[ "${outcome}" == failed ]]; then
      FAILED+=("${label}")
    else
      FAILED+=("${label} (${outcome})")
    fi
    BIN_FAIL[${key}]=$((BIN_FAIL[${key}] + 1))
    record_failure "${test_status}"
  fi
  if [[ "${dt}" == unavailable && "${test_status}" -ne 0 ]]; then
    # The failure above already records the missing result; there is no duration.
    return 0
  elif [[ ! "${dt}" =~ ^[0-9]+([.][0-9]+)?$ ]]; then
    echo "!! live suite: ${label} — wall time unavailable" >&2
    FAILED+=("${label} (timing)")
    BIN_FAIL[${key}]=$((BIN_FAIL[${key}] + 1))
    record_failure 1
    dt=0.0
  elif next_secs="$(awk -v s="${BIN_SECS[${key}]}" -v d="${dt}" 'BEGIN{printf "%.1f", s + d}')"; then
    if [[ "${next_secs}" =~ ^[0-9]+([.][0-9]+)?$ ]]; then
      BIN_SECS[${key}]="${next_secs}"
    else
      timing_status=1
      echo "!! live suite: ${label} — timing helper returned invalid duration" >&2
      FAILED+=("${label} (timing)")
      BIN_FAIL[${key}]=$((BIN_FAIL[${key}] + 1))
      record_failure "${timing_status}"
    fi
  else
    timing_status=$?
    echo "!! live suite: ${label} — timing helper failed (status ${timing_status})" >&2
    FAILED+=("${label} (timing)")
    BIN_FAIL[${key}]=$((BIN_FAIL[${key}] + 1))
    record_failure "${timing_status}"
  fi
  TIMINGS+=("${dt} ${label} ${rss}")
}

# Run every ignored test in test binary $2 of package $1, one process per test.
run_bin() {
  local pkg="$1" bin="$2" quarantined="${3:-false}" key="$1::$2"
  # `lib` selects the package unit-test target (ignored live tests under src/);
  # anything else is a tests/*.rs integration binary.
  local target=(--test "${bin}")
  [[ "${bin}" == "lib" ]] && target=(--lib)
  local names=()
  # Enumerate the ignored test names. `--list` lines look like `tests::foo: test`;
  # strip the trailing `: test` to get the exact filter. Compilation already
  # succeeded (see the up-front --no-run), so an empty list means the binary
  # genuinely has no ignored tests, not that it failed to build.
  # Capture `--list` output separately so its exit status is checked: this script has no
  # `set -e`, so an unchecked enumeration failure would otherwise fall through to the
  # empty-`names` branch and masquerade as "no ignored tests". The explicit `if` checks the
  # exit status and records it instead of silently dropping the failure.
  local list_output
  local list_status
  if list_output="$(cargo test --locked -p "${pkg}" --features python "${target[@]}" -- --ignored --list 2>/dev/null)"; then
    :
  else
    list_status=$?
    echo "!! live suite: ${pkg}::${bin} — failed to enumerate ignored tests" >&2
    bin_seen "${key}"
    BIN_STATUS[${key}]=enumeration-failed
    BIN_FAIL[${key}]=$((BIN_FAIL[${key}] + 1))
    FAILED+=("${pkg}::${bin} (enumeration)")
    record_failure "${list_status}"
    return 0
  fi
  # Parse the enumerated output separately so a parser failure cannot disappear inside
  # mapfile's process substitution. The collector records parser failures and exits with
  # the raw helper status after completing the remaining bounded triage work.
  local names_output
  local names_status
  if names_output="$(printf '%s\n' "${list_output}" | sed -n 's/: test$//p')"; then
    :
  else
    names_status=$?
    echo "!! live suite: ${pkg}::${bin} — failed to parse ignored-test enumeration" >&2
    bin_seen "${key}"
    BIN_STATUS[${key}]=parse-failed
    BIN_FAIL[${key}]=$((BIN_FAIL[${key}] + 1))
    FAILED+=("${pkg}::${bin} (parse enumeration)")
    record_failure "${names_status}"
    return 0
  fi
  if [[ -n "${names_output}" ]]; then
    mapfile -t names <<<"${names_output}"
  else
    names=()
  fi
  bin_seen "${key}"
  BIN_DISCOVERED[${key}]=${#names[@]}
  if [[ ${#names[@]} -eq 0 ]]; then
    BIN_STATUS[${key}]=no-runnable
    if [[ "${quarantined}" == true ]]; then
      echo "ERROR: ${pkg}::${bin} is quarantined but has no ignored tests" >&2
      BIN_STATUS[${key}]=invalid-quarantine
      BIN_FAIL[${key}]=$((BIN_FAIL[${key}] + 1))
      FAILED+=("${pkg}::${bin} (quarantine)")
      record_failure 1
    else
      echo "== live suite: ${pkg}::${bin} — no ignored tests, skipping =="
    fi
    return 0
  fi
  DISCOVERED_COUNT=$((DISCOVERED_COUNT + ${#names[@]}))
  if [[ "${quarantined}" == true ]]; then
    QUARANTINED_COUNT=$((QUARANTINED_COUNT + ${#names[@]}))
    BIN_STATUS[${key}]=quarantined
    BIN_QUARANTINED[${key}]=${#names[@]}
    QUARANTINED+=("${pkg}::${bin}")
    echo "== live suite: ${pkg}::${bin} — SKIPPED (quarantined; reason + upstream repro in scripts/live_quarantine.txt) =="
    return 0
  fi
  RUNNABLE_COUNT=$((RUNNABLE_COUNT + ${#names[@]}))
  echo "== live suite: ${pkg}::${bin} (${#names[@]} ignored test(s), one process per test) =="
  # Final passed/failed status is assigned after every in-flight test has reported.
  BIN_STATUS[${key}]=runnable
  local name invocation_status
  for name in "${names[@]}"; do
    # The shared invocation applies the deadline, private TMPDIR, measurements and
    # BLR_LIVE_TEST_JOBS scheduling; blr_live_on_result records each outcome.
    if blr_live_test "${pkg}" "${bin}" "${name}" -- \
      cargo test --locked -p "${pkg}" --features python "${target[@]}" -- --ignored --exact "${name}" --nocapture; then
      :
    else
      invocation_status=$?
      echo "!! live suite: ${pkg}::${bin}::${name} — shared invocation failed (status ${invocation_status})" >&2
      FAILED+=("${pkg}::${bin}::${name} (invocation)")
      BIN_FAIL[${key}]=$((BIN_FAIL[${key}] + 1))
      record_failure "${invocation_status}"
    fi
  done
}

# Compile every live test binary up front so an empty enumeration below can only
# mean "no ignored tests", never "failed to compile".
echo "== live suite: compiling all test binaries =="
if cargo test --locked -p blr --features python --no-run; then
  :
else
  compile_status=$?
  echo "up-front compile failed (blr) — aborting before enumeration" >&2
  exit "${compile_status}"
fi
if cargo test --locked -p blr_sys --features python --no-run; then
  :
else
  compile_status=$?
  echo "up-front compile failed (blr_sys) — aborting before enumeration" >&2
  exit "${compile_status}"
fi

# blr crate: discover and run every integration-test binary.
shopt -s nullglob
found_any=false
for path in crates/blr/tests/*.rs; do
  found_any=true
  bin="$(basename "${path}" .rs)"
  selected "${bin}" || continue
  SELECTED_MATCHED=$((SELECTED_MATCHED + 1))
  if blr_is_quarantined "${bin}"; then
    run_bin blr "${bin}" true
  else
    run_bin blr "${bin}" false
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
  run_bin blr lib false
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
    run_bin blr_sys "${bin}" true
  else
    run_bin blr_sys "${bin}" false
  fi
done
if [[ "${found_any_sys}" != true ]]; then
  echo "ERROR: no test files found under crates/blr_sys/tests/*.rs (wrong CWD or moved dir?)" >&2
  exit 1
fi

if selected "lib"; then
  SELECTED_MATCHED=$((SELECTED_MATCHED + 1))
  run_bin blr_sys lib false
fi

# Collect every in-flight test (BLR_LIVE_TEST_JOBS>1), then settle per-binary status.
blr_live_wait_all
for key in "${BIN_ORDER[@]}"; do
  if [[ "${BIN_STATUS[${key}]}" == runnable ]]; then
    if [[ "${BIN_FAIL[${key}]}" -eq 0 ]]; then
      BIN_STATUS[${key}]=passed
    else
      BIN_STATUS[${key}]=failed
    fi
  fi
done

if [[ ${#ONLY[@]} -gt 0 && ${SELECTED_MATCHED} -eq 0 ]]; then
  echo "ERROR: --only filter (${ONLY[*]}) matched no test binary" >&2
  if [[ "${FIRST_FAILURE_STATUS}" -ne 0 ]]; then
    exit "${FIRST_FAILURE_STATUS}"
  fi
  exit 1
fi

if [[ "${RUNNABLE_COUNT}" -eq 0 && "${FIRST_FAILURE_STATUS}" -eq 0 ]]; then
  echo "ERROR: live suite discovered no runnable ignored tests" >&2
  FIRST_FAILURE_STATUS=1
fi
if [[ ${#ONLY[@]} -eq 0 && "${RUNNABLE_COUNT}" -lt "${BLR_LIVE_MIN_RUNNABLE_TESTS}" \
   && "${FIRST_FAILURE_STATUS}" -eq 0 ]]; then
  echo "ERROR: live suite found ${RUNNABLE_COUNT} runnable ignored test(s), below the versioned minimum ${BLR_LIVE_MIN_RUNNABLE_TESTS} (scripts/live_test_baseline.txt)" >&2
  FIRST_FAILURE_STATUS=1
fi

timing_output=''
if [[ ${#TIMINGS[@]} -gt 0 ]]; then
  if timing_output="$(printf '%s\n' "${TIMINGS[@]}" | sort -rn | awk '{printf "  %8.1fs  %s  peak_rss=%s\n", $1, $2, $3}')"; then
    :
  else
    timing_status=$?
    echo "!! live suite: timing summary pipeline failed (status ${timing_status})" >&2
    FAILED+=("timing summary")
    record_failure "${timing_status}"
  fi
fi
printf 'LIVE SUMMARY: %d passed, %d failed, %d quarantined test(s)\n' \
  "${#PASSED[@]}" "${#FAILED[@]}" "${QUARANTINED_COUNT}"
printf 'LIVE INVENTORY: %d discovered, %d runnable, %d quarantined test(s)\n' \
  "${DISCOVERED_COUNT}" "${RUNNABLE_COUNT}" "${QUARANTINED_COUNT}"
if [[ ${#BIN_ORDER[@]} -gt 0 ]]; then
  echo 'LIVE CATEGORY SUMMARY (per test binary: status/discovered/passed/failed/quarantined/wall-time):'
  for key in "${BIN_ORDER[@]}"; do
    printf '  %-40s status=%-18s discovered=%3d passed=%3d failed=%3d quarantined=%3d wall_time=%8.1fs\n' \
      "${key}" "${BIN_STATUS[${key}]}" "${BIN_DISCOVERED[${key}]}" \
      "${BIN_PASS[${key}]}" "${BIN_FAIL[${key}]}" "${BIN_QUARANTINED[${key}]}" \
      "${BIN_SECS[${key}]}"
  done
fi
if [[ ${#TIMINGS[@]} -gt 0 ]]; then
  echo 'LIVE TIMING (per test, wall-clock seconds and peak RSS, slowest first):'
  [[ -z "${timing_output}" ]] || printf '%s\n' "${timing_output}"
fi
for t in "${QUARANTINED[@]:-}"; do
  [[ -n "${t}" ]] && printf 'QUARANTINED: %s (see scripts/live_quarantine.txt)\n' "${t}"
done
for t in "${FAILED[@]:-}"; do
  [[ -n "${t}" ]] && printf 'FAILED: %s\n' "${t}"
done
if [[ "${FIRST_FAILURE_STATUS}" -ne 0 ]]; then
  exit "${FIRST_FAILURE_STATUS}"
fi
exit 0
