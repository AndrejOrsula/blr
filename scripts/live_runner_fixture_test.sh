#!/usr/bin/env bash
# Deterministic host fixture for the live-runner evidence contract.
#
# This never needs Blender: a fake cargo executable supplies compile, list, and
# test outcomes to both runner entrypoints.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ORIGINAL_PATH="${PATH}"
FIXTURE_ROOT="$(mktemp -d)"
trap 'rm -rf "${FIXTURE_ROOT}"' EXIT
FAKE_BIN="${FIXTURE_ROOT}/bin"
mkdir -p "${FAKE_BIN}"

cat >"${FAKE_BIN}/cargo" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
if [[ " $* " == *" --no-run "* ]]; then
  [[ -z "${FAKE_CALL_LOG:-}" ]] || printf '%s\n' "$*" >>"${FAKE_CALL_LOG}"
  exit "${FAKE_COMPILE_STATUS:-0}"
fi
if [[ " $* " == *" --list "* ]]; then
  [[ -z "${FAKE_CALL_LOG:-}" ]] || printf '%s\n' "$*" >>"${FAKE_CALL_LOG}"
  case "${FAKE_MODE:-one}" in
    empty) exit 0 ;;
    list-failure) exit "${FAKE_LIST_STATUS:-29}" ;;
    one) printf 'tests::fixture: test\n'; exit 0 ;;
    two) printf 'tests::first: test\ntests::second: test\n'; exit 0 ;;
    three) printf 'tests::first: test\ntests::second: test\ntests::third: test\n'; exit 0 ;;
    *) echo "unknown fixture mode: ${FAKE_MODE}" >&2; exit 2 ;;
  esac
fi
[[ -z "${FAKE_CALL_LOG:-}" ]] || printf '%s\n' "$*" >>"${FAKE_CALL_LOG}"
if [[ -n "${FAKE_FAIL_NAME:-}" && " $* " == *" --exact ${FAKE_FAIL_NAME} "* ]]; then
  exit "${FAKE_TEST_STATUS:-37}"
fi
exit "${FAKE_TEST_STATUS:-0}"
EOF
chmod 0755 "${FAKE_BIN}/cargo"

cat >"${FAKE_BIN}/awk" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
if [[ "${FAKE_AWK_MODE:-}" == fail ]]; then
  exit "${FAKE_AWK_STATUS:-43}"
fi
# Model mawk's comma-decimal output when the caller does not pin its locale.
if [[ "${FAKE_AWK_MODE:-}" == decimal && "${LC_ALL:-}" != C ]]; then
  printf '0,0'
  exit 0
fi
exec /usr/bin/awk "$@"
EOF
chmod 0755 "${FAKE_BIN}/awk"

cat >"${FAKE_BIN}/sed" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
if [[ "${FAKE_SED_MODE:-}" == fail ]]; then
  exit "${FAKE_SED_STATUS:-47}"
fi
exec /usr/bin/sed "$@"
EOF
chmod 0755 "${FAKE_BIN}/sed"

run_runner_args() {
  local runner="$1" mode="$2" expected="$3"
  shift 3
  local output status
  if output="$(
    PATH="${FAKE_BIN}:${ORIGINAL_PATH}" \
      FAKE_MODE="${mode}" \
      FAKE_COMPILE_STATUS="${FAKE_COMPILE_STATUS:-0}" \
      FAKE_LIST_STATUS="${FAKE_LIST_STATUS:-29}" \
      FAKE_TEST_STATUS="${FAKE_TEST_STATUS:-0}" \
      FAKE_FAIL_NAME="${FAKE_FAIL_NAME:-}" \
      FAKE_AWK_MODE="${FAKE_AWK_MODE:-}" \
      FAKE_AWK_STATUS="${FAKE_AWK_STATUS:-43}" \
      FAKE_SED_MODE="${FAKE_SED_MODE:-}" \
      FAKE_SED_STATUS="${FAKE_SED_STATUS:-47}" \
      FAKE_CALL_LOG="${FAKE_CALL_LOG:-}" \
      BLR_LIVE_QUARANTINE="${FAKE_QUARANTINE:-}" \
      bash "${REPO_ROOT}/scripts/${runner}" "$@" 2>&1
  )"; then
    status=0
  else
    status=$?
  fi
  if [[ "${status}" -ne "${expected}" ]]; then
    echo "${runner} ${mode}: expected exit ${expected}, got ${status}" >&2
    printf '%s\n' "${output}" >&2
    return 1
  fi
  printf '%s\n' "${output}"
}

run_runner() {
  run_runner_args "$1" "$2" "$3" --only smoke
}

# Both runners must reject a discovered binary with no ignored tests.
run_runner run_live_tests.sh empty 1 >/dev/null
run_runner collect_live_tests.sh empty 1 >/dev/null

# Every repeated --only name must resolve to a discovered binary. A valid name
# mixed with an unknown name must fail instead of silently running the valid one.
run_runner_args run_live_tests.sh one 1 --only smoke --only missing >/dev/null
run_runner_args collect_live_tests.sh one 1 --only smoke --only missing >/dev/null

# A failed test, list, or upfront compile must retain cargo's raw status.
FAKE_TEST_STATUS=37
run_runner run_live_tests.sh one 37 >/dev/null
run_runner collect_live_tests.sh one 37 >/dev/null
FAKE_TEST_STATUS=0
# A first-test failure must not be hidden by a later passing test. This guards
# Bash's disabled-errexit behavior when a function is invoked in an `||` list.
FAKE_FAIL_NAME=tests::first
FAKE_TEST_STATUS=37
run_runner run_live_tests.sh two 37 >/dev/null
run_runner collect_live_tests.sh two 37 >/dev/null
unset FAKE_FAIL_NAME
FAKE_TEST_STATUS=0
FAKE_LIST_STATUS=29
run_runner run_live_tests.sh list-failure 29 >/dev/null
run_runner collect_live_tests.sh list-failure 29 >/dev/null
FAKE_LIST_STATUS=29
# A parser failure after cargo successfully enumerates must remain fatal; this is
# the status that mapfile's old process substitution hid.
FAKE_SED_MODE=fail
FAKE_SED_STATUS=47
run_runner run_live_tests.sh one 47 >/dev/null
run_runner collect_live_tests.sh one 47 >/dev/null
unset FAKE_SED_MODE FAKE_SED_STATUS
FAKE_COMPILE_STATUS=23
run_runner run_live_tests.sh one 23 >/dev/null
run_runner collect_live_tests.sh one 23 >/dev/null
unset FAKE_COMPILE_STATUS

# Collector timing helpers are fail-closed. A hostile awk must preserve its raw
# status rather than producing a plausible zero-duration summary.
FAKE_AWK_MODE=fail
FAKE_AWK_STATUS=43
run_runner collect_live_tests.sh one 43 >/dev/null
FAKE_TEST_STATUS=37
run_runner collect_live_tests.sh one 37 >/dev/null
FAKE_TEST_STATUS=0
unset FAKE_AWK_MODE FAKE_AWK_STATUS

# A caller's numeric locale must not turn valid timing into a parser failure.
FAKE_AWK_MODE=decimal
LC_ALL=C.UTF-8 run_runner collect_live_tests.sh one 0 >/dev/null
unset FAKE_AWK_MODE

# The collector must expose complete per-binary metadata for a runnable test.
category_output="$(run_runner collect_live_tests.sh one 0)"
[[ "${category_output}" == *"status=passed"* ]]
[[ "${category_output}" == *"discovered="* ]]
[[ "${category_output}" == *"passed="* ]]
[[ "${category_output}" == *"failed="* ]]

# The unfiltered gate must discover both packages and both unit-test targets, then
# invoke each discovered test in its own cargo process. Three fake tests per target
# keep the versioned lower-bound check meaningful without Blender.
assert_call_once() {
  local log="$1" expected="$2" actual
  if actual="$(grep -Fxc -- "${expected}" "${log}")"; then
    :
  else
    actual=0
  fi
  [[ "${actual}" == 1 ]] || {
    echo "expected exactly one fake cargo call: ${expected} (got ${actual})" >&2
    return 1
  }
}

for runner in run_live_tests.sh collect_live_tests.sh; do
  unfiltered_log="${FIXTURE_ROOT}/${runner}.calls"
  : >"${unfiltered_log}"
  FAKE_CALL_LOG="${unfiltered_log}" run_runner_args "${runner}" three 0 >/dev/null
  for call in \
    "test --locked -p blr --features python --test smoke -- --ignored --list" \
    "test --locked -p blr --features python --lib -- --ignored --list" \
    "test --locked -p blr_sys --features python --test runtime_bpy -- --ignored --list" \
    "test --locked -p blr_sys --features python --lib -- --ignored --list" \
    "test --locked -p blr --features python --test smoke -- --ignored --exact tests::first" \
    "test --locked -p blr --features python --test smoke -- --ignored --exact tests::second" \
    "test --locked -p blr --features python --test smoke -- --ignored --exact tests::third" \
    "test --locked -p blr --features python --lib -- --ignored --exact tests::first" \
    "test --locked -p blr --features python --lib -- --ignored --exact tests::second" \
    "test --locked -p blr --features python --lib -- --ignored --exact tests::third" \
    "test --locked -p blr_sys --features python --test runtime_bpy -- --ignored --exact tests::first" \
    "test --locked -p blr_sys --features python --test runtime_bpy -- --ignored --exact tests::second" \
    "test --locked -p blr_sys --features python --test runtime_bpy -- --ignored --exact tests::third" \
    "test --locked -p blr_sys --features python --lib -- --ignored --exact tests::first" \
    "test --locked -p blr_sys --features python --lib -- --ignored --exact tests::second" \
    "test --locked -p blr_sys --features python --lib -- --ignored --exact tests::third"; do
    assert_call_once "${unfiltered_log}" "${call}"
  done
done

write_quarantine() {
  local name="$1" body="$2"
  local path="${FIXTURE_ROOT}/${name}.txt"
  printf '%s\n' "${body}" >"${path}"
  printf '%s\n' "${path}"
}

check_quarantine() {
  local name="$1" expected="$2" body="$3"
  local path status
  path="$(write_quarantine "${name}" "${body}")"
  if BLR_LIVE_QUARANTINE="${path}" bash -c \
    'source "$1"; blr_load_quarantine "$2"' _ \
    "${REPO_ROOT}/scripts/live_quarantine.lib.sh" "${REPO_ROOT}" \
    >/dev/null 2>&1; then
    status=0
  else
    status=$?
  fi
  if [[ "${expected}" == fail && "${status}" -eq 0 ]]; then
    echo "${name}: malformed quarantine was accepted" >&2
    return 1
  fi
  if [[ "${expected}" == pass && "${status}" -ne 0 ]]; then
    echo "${name}: valid quarantine was rejected" >&2
    return 1
  fi
}

write_baseline() {
  local name="$1" body="$2"
  local root="${FIXTURE_ROOT}/${name}-root"
  mkdir -p "${root}/scripts"
  if [[ "${body}" != "__MISSING_FILE__" ]]; then
    printf '%s\n' "${body}" >"${root}/scripts/live_test_baseline.txt"
  fi
  printf '%s\n' "${root}"
}

check_baseline() {
  local name="$1" expected="$2" body="$3"
  local root status
  root="$(write_baseline "${name}" "${body}")"
  if bash -c 'source "$1"; blr_load_live_baseline "$2"' _ \
    "${REPO_ROOT}/scripts/live_quarantine.lib.sh" "${root}" \
    >/dev/null 2>&1; then
    status=0
  else
    status=$?
  fi
  if [[ "${expected}" == fail && "${status}" -eq 0 ]]; then
    echo "${name}: malformed baseline was accepted" >&2
    return 1
  fi
  if [[ "${expected}" == pass && "${status}" -ne 0 ]]; then
    echo "${name}: valid baseline was rejected" >&2
    return 1
  fi
}

# Quarantine summary counts tests, matching the inventory and category units.
quarantined_path="$(write_quarantine summary-quarantine $'# Entry: smoke\n# Reason: fixture\n# Date: 2026-09-03\n# Upstream: scripts/quarantine/mantaflow_fluid_crash.py\nsmoke')"
FAKE_QUARANTINE="${quarantined_path}"
summary_output="$(run_runner_args collect_live_tests.sh one 1 --only smoke)"
[[ "${summary_output}" == *'LIVE SUMMARY: 0 passed, 0 failed, 1 quarantined test(s)'* ]]
[[ "${summary_output}" == *'LIVE INVENTORY: 1 discovered, 0 runnable, 1 quarantined test(s)'* ]]
unset FAKE_QUARANTINE

# Parse the committed file itself before exercising malformed temporary files.
if ! bash -c 'source "$1"; blr_load_quarantine "$2"' _ \
  "${REPO_ROOT}/scripts/live_quarantine.lib.sh" "${REPO_ROOT}" \
  >/dev/null 2>&1; then
  echo 'committed quarantine was rejected' >&2
  exit 1
fi

valid_entry='# Entry: smoke
# Reason: fixture metadata
# Date: 2026-09-03
# Upstream: scripts/quarantine/mantaflow_fluid_crash.py (fixture reproduction)
smoke'
check_quarantine valid pass "${valid_entry}"
check_quarantine valid-url pass $'# Entry: smoke\n# Reason: fixture metadata\n# Date: 2026-09-03\n# Upstream: https://example.invalid/issues/123 (fixture report)\nsmoke'
check_quarantine missing-metadata fail $'smoke'
check_quarantine missing-reason fail $'# Entry: smoke\n# Date: 2026-09-03\n# Upstream: scripts/quarantine/mantaflow_fluid_crash.py\nsmoke'
check_quarantine duplicate-entry fail "${valid_entry}
${valid_entry}"
check_quarantine stale-entry fail $'# Entry: does_not_exist\n# Reason: fixture\n# Date: 2026-09-03\n# Upstream: scripts/quarantine/mantaflow_fluid_crash.py\ndoes_not_exist'
check_quarantine invalid-entry fail $'# Entry: smoke bad\n# Reason: fixture\n# Date: 2026-09-03\n# Upstream: scripts/quarantine/mantaflow_fluid_crash.py\nsmoke bad'
check_quarantine malformed-date fail $'# Entry: smoke\n# Reason: fixture\n# Date: yesterday\n# Upstream: scripts/quarantine/mantaflow_fluid_crash.py\nsmoke'
check_quarantine bogus-upstream fail $'# Entry: smoke\n# Reason: fixture\n# Date: 2026-09-03\n# Upstream: scripts/quarantine/not-a-real-repro.py\nsmoke'
check_quarantine duplicate-reason fail $'# Entry: smoke\n# Reason: fixture\n# Reason: duplicate\n# Date: 2026-09-03\n# Upstream: scripts/quarantine/mantaflow_fluid_crash.py\nsmoke'
check_quarantine duplicate-date fail $'# Entry: smoke\n# Reason: fixture\n# Date: 2026-09-03\n# Date: 2026-09-04\n# Upstream: scripts/quarantine/mantaflow_fluid_crash.py\nsmoke'
check_quarantine duplicate-upstream fail $'# Entry: smoke\n# Reason: fixture\n# Date: 2026-09-03\n# Upstream: scripts/quarantine/mantaflow_fluid_crash.py\n# Upstream: https://example.invalid/issues/123\nsmoke'
check_quarantine unknown-metadata fail $'# Entry: smoke\n# Reason: fixture\n# Owner: fixture\n# Date: 2026-09-03\n# Upstream: scripts/quarantine/mantaflow_fluid_crash.py\nsmoke'
check_quarantine metadata-data-mismatch fail $'# Entry: smoke\n# Reason: fixture\n# Date: 2026-09-03\n# Upstream: scripts/quarantine/mantaflow_fluid_crash.py\nother'
check_quarantine unterminated-metadata fail $'# Entry: smoke\n# Reason: fixture\n# Date: 2026-09-03\n# Upstream: scripts/quarantine/mantaflow_fluid_crash.py'
check_quarantine invalid-inline-comment fail $'# Entry: smoke\n# Reason: fixture\n# Date: 2026-09-03\n# Upstream: scripts/quarantine/mantaflow_fluid_crash.py\nsmoke#comment'
check_quarantine indented-comment fail $'# Entry: smoke\n# Reason: fixture\n# Date: 2026-09-03\n# Upstream: scripts/quarantine/mantaflow_fluid_crash.py\n  # hidden comment'
check_quarantine impossible-calendar-date fail $'# Entry: smoke\n# Reason: fixture\n# Date: 2026-02-29\n# Upstream: scripts/quarantine/mantaflow_fluid_crash.py\nsmoke'
check_quarantine traversal-upstream fail $'# Entry: smoke\n# Reason: fixture\n# Date: 2026-09-03\n# Upstream: ../scripts/quarantine/mantaflow_fluid_crash.py\nsmoke'
check_quarantine absolute-upstream fail $'# Entry: smoke\n# Reason: fixture\n# Date: 2026-09-03\n# Upstream: /etc/passwd\nsmoke'

# The lower bound is a single canonical positive integer. Every malformed
# shape must fail before either runner can compare a discovered count to it.
check_baseline missing-file fail __MISSING_FILE__
check_baseline missing-setting fail '# no minimum configured'
check_baseline duplicate-setting fail $'MIN_RUNNABLE_TESTS=71\nMIN_RUNNABLE_TESTS=72'
check_baseline zero-value fail 'MIN_RUNNABLE_TESTS=0'
check_baseline leading-zero-value fail 'MIN_RUNNABLE_TESTS=071'
check_baseline malformed-value fail 'MIN_RUNNABLE_TESTS=seventy-one'

# Values beyond Bash's signed 64-bit arithmetic range must be rejected while
# loading the versioned lower-bound contract.
overflow_root="${FIXTURE_ROOT}/overflow-root"
mkdir -p "${overflow_root}/scripts"
printf '%s\n' 'MIN_RUNNABLE_TESTS=9223372036854775808' >"${overflow_root}/scripts/live_test_baseline.txt"
if bash -c 'source "$1"; blr_load_live_baseline "$2"' _ \
  "${REPO_ROOT}/scripts/live_quarantine.lib.sh" "${overflow_root}" \
  >/dev/null 2>&1; then
  echo 'overflow baseline was accepted' >&2
  exit 1
fi
