#!/usr/bin/env bash
# Deterministic host fixture for the per-test deadline shared by run_live_tests.sh and
# collect_live_tests.sh (scripts/live_runner.lib.sh), and for the validation of its
# BLR_LIVE_TEST_TIMEOUT_SECONDS and BLR_LIVE_TEST_JOBS settings.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ORIGINAL_PATH="${PATH}"
FIXTURE_ROOT="$(mktemp -d)"
trap 'rm -rf -- "${FIXTURE_ROOT}"' EXIT
FAKE_BIN="${FIXTURE_ROOT}/bin"
mkdir -p "${FAKE_BIN}"

if ! timeout_version="$(timeout --version 2>&1)" \
  || [[ "${timeout_version}" != *"coreutils"* ]]; then
  echo "fixture requires GNU coreutils timeout" >&2
  exit 1
fi

cat >"${FAKE_BIN}/cargo" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >>"${FAKE_CALL_LOG}"
if [[ " $* " == *" --no-run "* ]]; then
  exit 0
fi
if [[ " $* " == *" --list "* ]]; then
  [[ "${FAKE_MODE}" == no-op ]] && exit 0
  printf 'tests::fixture: test\n'
  # Triage must continue past a hung test: list a second, passing test after it.
  [[ "${FAKE_MODE}" != hang-then-pass ]] || printf 'tests::after: test\n'
  exit 0
fi
if [[ "${FAKE_MODE}" == hang-then-pass && " $* " == *" --exact tests::after "* ]]; then
  exit 0
fi
if [[ " $* " != *" --exact tests::fixture "* ]]; then
  echo "fixture received unexpected cargo arguments: $*" >&2
  exit 91
fi
[[ "${FAKE_MODE}" != hang-then-pass ]] || FAKE_MODE=hang-ignore
case "${FAKE_MODE}" in
  pass) exit 0 ;;
  fail) exit 37 ;;
  exit-124) exit 124 ;;
  exit-137) exit 137 ;;
  signal) kill -TERM "$$" ;;
  term-exit)
    trap 'exit 0' TERM
    while :; do sleep 60 & wait "$!" || :; done
    ;;
  hang-ignore)
    trap '' TERM
    (
      trap '' TERM
      while :; do sleep 60 & wait "$!" || :; done
    ) &
    child_pid=$!
    process_group="$(ps -o pgid= -p "$$" | tr -d ' ')"
    child_group="$(ps -o pgid= -p "${child_pid}" | tr -d ' ')"
    printf '%s %s %s %s\n' "$$" "${process_group}" "${PPID}" "${child_group}" >"${FAKE_PID_FILE}"
    while :; do sleep 60 & wait "$!" || :; done
    ;;
  *) echo "unknown fake cargo mode: ${FAKE_MODE}" >&2; exit 92 ;;
esac
EOF
chmod 0755 "${FAKE_BIN}/cargo"

fail() {
  echo "FAIL: $*" >&2
  exit 1
}

run_runner() {
  local mode="$1" timeout_seconds="$2" expected_status="$3" log="$4" pid_file="$5"
  shift 5
  local output status
  if output="$(env \
    PATH="${FAKE_BIN}:${ORIGINAL_PATH}" \
    FAKE_MODE="${mode}" \
    FAKE_CALL_LOG="${log}" \
    FAKE_PID_FILE="${pid_file}" \
    BLR_LIVE_TEST_TIMEOUT_SECONDS="${timeout_seconds}" \
    BLR_LIVE_TEST_JOBS="${FIXTURE_JOBS:-1}" \
    bash "${REPO_ROOT}/scripts/${FIXTURE_RUNNER:-run_live_tests.sh}" --only smoke "$@" 2>&1)"; then
    status=0
  else
    status=$?
  fi
  if [[ "${status}" -ne "${expected_status}" ]]; then
    echo "${FIXTURE_RUNNER:-run_live_tests.sh} mode=${mode} expected status ${expected_status}, got ${status}" >&2
    printf '%s\n' "${output}" >&2
    return 1
  fi
  printf '%s\n' "${output}"
}

assert_call_once() {
  local log="$1" expected="$2" actual
  if actual="$(grep -Fxc -- "${expected}" "${log}")"; then :; else actual=0; fi
  [[ "${actual}" == 1 ]] || fail "expected one fake cargo call ${expected@Q}, got ${actual}"
}

# Invalid timeout or concurrency settings fail in both runners before even the
# up-front compile invokes Cargo. BLR_LIVE_TEST_JOBS uses the deadline's validator:
# a canonical positive base-10 integer within signed 64-bit range.
invalid_log="${FIXTURE_ROOT}/invalid.calls"
for runner in run_live_tests.sh collect_live_tests.sh; do
  for invalid in 0 01 -1 +2 ' 2' 1.5 abc 9223372036854775808; do
    : >"${invalid_log}"
    invalid_output="$(FIXTURE_RUNNER="${runner}" \
      run_runner pass "${invalid}" 2 "${invalid_log}" "${FIXTURE_ROOT}/invalid.pids")"
    [[ "${invalid_output}" == *'ERROR: BLR_LIVE_TEST_TIMEOUT_SECONDS must be a positive base-10 integer without leading zeroes'* ]] \
      || fail "${runner}: invalid timeout ${invalid@Q} was not rejected explicitly"
    [[ ! -s "${invalid_log}" ]] || fail "${runner}: invalid timeout ${invalid@Q} invoked cargo"
    invalid_output="$(FIXTURE_RUNNER="${runner}" FIXTURE_JOBS="${invalid}" \
      run_runner pass 30 2 "${invalid_log}" "${FIXTURE_ROOT}/invalid.pids")"
    [[ "${invalid_output}" == *'ERROR: BLR_LIVE_TEST_JOBS must be a positive base-10 integer without leading zeroes'* ]] \
      || fail "${runner}: invalid BLR_LIVE_TEST_JOBS ${invalid@Q} was not rejected explicitly"
    [[ ! -s "${invalid_log}" ]] || fail "${runner}: invalid BLR_LIVE_TEST_JOBS ${invalid@Q} invoked cargo"
  done
done

# The selected test still invokes Cargo with the exact existing argv and status.
pass_log="${FIXTURE_ROOT}/pass.calls"
: >"${pass_log}"
run_runner pass 30 0 "${pass_log}" "${FIXTURE_ROOT}/pass.pids" >/dev/null
assert_call_once "${pass_log}" 'test --locked -p blr --features python --no-run'
assert_call_once "${pass_log}" 'test --locked -p blr_sys --features python --no-run'
assert_call_once "${pass_log}" 'test --locked -p blr --features python --test smoke -- --ignored --list'
assert_call_once "${pass_log}" 'test --locked -p blr --features python --test smoke -- --ignored --exact tests::fixture --nocapture'

failure_log="${FIXTURE_ROOT}/failure.calls"
: >"${failure_log}"
run_runner fail 30 37 "${failure_log}" "${FIXTURE_ROOT}/failure.pids" >/dev/null
assert_call_once "${failure_log}" 'test --locked -p blr --features python --test smoke -- --ignored --exact tests::fixture --nocapture'

signal_log="${FIXTURE_ROOT}/signal.calls"
: >"${signal_log}"
run_runner signal 30 143 "${signal_log}" "${FIXTURE_ROOT}/signal.pids" >/dev/null
assert_call_once "${signal_log}" 'test --locked -p blr --features python --test smoke -- --ignored --exact tests::fixture --nocapture'

# A test that exits 124 or 137 on its own (an OOM kill is 137) well before its deadline
# is an ordinary failure with that status, not a deadline failure, in both runners and
# both scheduling modes.
for runner in run_live_tests.sh collect_live_tests.sh; do
  for jobs in 1 2; do
    for own_status in 124 137; do
      own_log="${FIXTURE_ROOT}/own-${own_status}.calls"
      : >"${own_log}"
      own_output="$(FIXTURE_RUNNER="${runner}" FIXTURE_JOBS="${jobs}" \
        run_runner "exit-${own_status}" 30 "${own_status}" "${own_log}" "${FIXTURE_ROOT}/own.pids")" \
        || fail "${runner} BLR_LIVE_TEST_JOBS=${jobs}: own exit ${own_status} changed the run status"
      [[ "${own_output}" != *'deadline exceeded'* ]] \
        || fail "${runner} BLR_LIVE_TEST_JOBS=${jobs}: own exit ${own_status} was reported as a deadline"$'\n'"${own_output}"
      [[ "${own_output}" == *"== live result: blr::smoke::tests::fixture outcome=failed status=${own_status} wall_time="* ]] \
        || fail "${runner} BLR_LIVE_TEST_JOBS=${jobs}: own exit ${own_status} result line missing"$'\n'"${own_output}"
      assert_call_once "${own_log}" 'test --locked -p blr --features python --test smoke -- --ignored --exact tests::fixture --nocapture'
    done
  done
done

# A command that exits zero after handling timeout TERM must still fail the gate.
term_log="${FIXTURE_ROOT}/term.calls"
: >"${term_log}"
term_output="$(run_runner term-exit 1 124 "${term_log}" "${FIXTURE_ROOT}/term.pids")"
[[ "${term_output}" == *'deadline exceeded after 1s (status 124)'* ]] \
  || fail "handled TERM did not produce an explicit timeout failure"

# A TERM-ignoring cargo process and its TERM-ignoring descendant must be killed
# by GNU timeout's owned command process group after the fixed 2s grace.
hang_log="${FIXTURE_ROOT}/hang.calls"
hang_pids="${FIXTURE_ROOT}/hang.pids"
: >"${hang_log}"
started="${SECONDS}"
hang_output="$(run_runner hang-ignore 1 137 "${hang_log}" "${hang_pids}")"
elapsed=$((SECONDS - started))
[[ "${elapsed}" -le 8 ]] || fail "deadline cleanup took too long (${elapsed}s)"
[[ "${hang_output}" == *'deadline exceeded after 1s (status 137)'* ]] \
  || fail "TERM-ignoring test did not report the timeout"
read -r cargo_pid process_group timeout_pid child_group <"${hang_pids}"
[[ "${timeout_pid}" == "${process_group}" && "${cargo_pid}" != "${process_group}" ]] \
  || fail "GNU timeout PID ${timeout_pid} did not own the selected process group ${process_group}"
[[ "${child_group}" == "${process_group}" ]] \
  || fail "owned descendant process group ${child_group} differs from timeout group ${process_group}"
group_rows="$(ps -eo pid=,pgid=,stat= | awk -v group="${process_group}" '$2 == group {print $1, $3}')"
running_members=0
defunct_members=0
while read -r pid state; do
  [[ -n "${pid:-}" ]] || continue
  if [[ "${state:0:1}" == Z ]]; then
    defunct_members=$((defunct_members + 1))
  else
    echo "owned process group ${process_group} still has running pid ${pid} (${state})" >&2
    running_members=$((running_members + 1))
  fi
done <<<"${group_rows}"
[[ "${running_members}" -eq 0 ]] \
  || fail "timeout left ${running_members} running process-group member(s)"
echo "timeout cleanup: no running process-group members; defunct=${defunct_members}"
assert_call_once "${hang_log}" 'test --locked -p blr --features python --test smoke -- --ignored --exact tests::fixture --nocapture'

# The deadline result line carries wall time and peak RSS next to the deadline message.
grep -Eqx -- '== live result: blr::smoke::tests::fixture outcome=deadline status=137 wall_time=[0-9]+[.][0-9]s peak_rss=([1-9][0-9]*KiB\(lower-bound\)|unavailable)' <<<"${hang_output}" \
  || fail "deadline result line lacks wall time or peak RSS"$'\n'"${hang_output}"

# The triage collector applies the same deadline. A hung, TERM-ignoring test is
# recorded as a deadline failure, triage continues with the next test, and the run
# keeps the raw timeout status. An outer bound turns a missing deadline into a
# failure instead of a hung fixture; output goes to a file because an orphaned
# TERM-ignoring test would otherwise hold a capture pipe open.
for jobs in 1 2; do
  collector_log="${FIXTURE_ROOT}/collector-${jobs}.calls"
  collector_pids="${FIXTURE_ROOT}/collector-${jobs}.pids"
  collector_file="${FIXTURE_ROOT}/collector-${jobs}.out"
  : >"${collector_log}"
  started="${SECONDS}"
  if timeout --kill-after=2s 30s env \
    PATH="${FAKE_BIN}:${ORIGINAL_PATH}" \
    FAKE_MODE=hang-then-pass \
    FAKE_CALL_LOG="${collector_log}" \
    FAKE_PID_FILE="${collector_pids}" \
    BLR_LIVE_TEST_TIMEOUT_SECONDS=1 \
    BLR_LIVE_TEST_JOBS="${jobs}" \
    bash "${REPO_ROOT}/scripts/collect_live_tests.sh" --only smoke >"${collector_file}" 2>&1; then
    collector_status=0
  else
    collector_status=$?
  fi
  elapsed=$((SECONDS - started))
  collector_output="$(<"${collector_file}")"
  if [[ "${collector_status}" -eq 124 ]]; then
    if [[ -s "${collector_pids}" ]]; then
      read -r _ hung_group _ _ <"${collector_pids}"
      kill -KILL -- "-${hung_group}" 2>/dev/null || :
    fi
    fail "collector BLR_LIVE_TEST_JOBS=${jobs} hung on a test without a deadline"$'\n'"${collector_output}"
  fi
  [[ "${collector_status}" -eq 137 ]] \
    || fail "collector BLR_LIVE_TEST_JOBS=${jobs} expected raw timeout status 137, got ${collector_status}"$'\n'"${collector_output}"
  [[ "${elapsed}" -le 12 ]] || fail "collector deadline cleanup took too long (${elapsed}s)"
  [[ "${collector_output}" == *'!! live suite: blr::smoke::tests::fixture — deadline exceeded after 1s (status 137)'* ]] \
    || fail "collector did not report the deadline"
  [[ "${collector_output}" == *'== live result: blr::smoke::tests::fixture outcome=deadline status=137 wall_time='* ]] \
    || fail "collector deadline result line missing"
  [[ "${collector_output}" == *'== live result: blr::smoke::tests::after outcome=passed status=0 wall_time='* ]] \
    || fail "collector did not continue triage after the deadline"
  [[ "${collector_output}" == *'LIVE SUMMARY: 1 passed, 1 failed, 0 quarantined test(s)'* ]] \
    || fail "collector summary does not record the deadline failure"
  [[ "${collector_output}" == *'FAILED: blr::smoke::tests::fixture (deadline exceeded after 1s)'* ]] \
    || fail "collector failure list does not name the deadline"
  assert_call_once "${collector_log}" 'test --locked -p blr --features python --test smoke -- --ignored --exact tests::fixture --nocapture'
  assert_call_once "${collector_log}" 'test --locked -p blr --features python --test smoke -- --ignored --exact tests::after --nocapture'
done

# The fail-fast gate keeps the deadline with BLR_LIVE_TEST_JOBS>1: the concurrently
# started passing test is reported and the run exits with the raw timeout status.
parallel_log="${FIXTURE_ROOT}/parallel-hang.calls"
: >"${parallel_log}"
parallel_output="$(FIXTURE_JOBS=2 run_runner hang-then-pass 1 137 "${parallel_log}" "${FIXTURE_ROOT}/parallel-hang.pids")"
[[ "${parallel_output}" == *'!! live suite: blr::smoke::tests::fixture — deadline exceeded after 1s (status 137)'* ]] \
  || fail "parallel gate did not report the deadline"
[[ "${parallel_output}" == *'== live result: blr::smoke::tests::after outcome=passed status=0'* ]] \
  || fail "parallel gate did not report the concurrently started test"
assert_call_once "${parallel_log}" 'test --locked -p blr --features python --test smoke -- --ignored --exact tests::after --nocapture'

# Empty discovery cannot masquerade as a successful no-op gate.
empty_log="${FIXTURE_ROOT}/empty.calls"
: >"${empty_log}"
run_runner no-op 30 1 "${empty_log}" "${FIXTURE_ROOT}/empty.pids" >/dev/null
if grep -q -- ' --ignored --exact ' "${empty_log}"; then
  fail "empty inventory unexpectedly launched a selected test"
fi

echo "live test deadline fixture passed"
