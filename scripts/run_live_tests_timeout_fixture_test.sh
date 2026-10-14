#!/usr/bin/env bash
# Deterministic host fixture for the per-test deadline in run_live_tests.sh.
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
  exit 0
fi
if [[ " $* " != *" --exact tests::fixture "* ]]; then
  echo "fixture received unexpected cargo arguments: $*" >&2
  exit 91
fi
case "${FAKE_MODE}" in
  pass) exit 0 ;;
  fail) exit 37 ;;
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
    bash "${REPO_ROOT}/scripts/run_live_tests.sh" --only smoke "$@" 2>&1)"; then
    status=0
  else
    status=$?
  fi
  if [[ "${status}" -ne "${expected_status}" ]]; then
    echo "mode=${mode} expected status ${expected_status}, got ${status}" >&2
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

# Invalid timeout settings fail before even the up-front compile invokes Cargo.
invalid_log="${FIXTURE_ROOT}/invalid.calls"
: >"${invalid_log}"
run_runner pass 0 2 "${invalid_log}" "${FIXTURE_ROOT}/invalid.pids" >/dev/null
[[ ! -s "${invalid_log}" ]] || fail "invalid timeout invoked cargo"

# The selected test still invokes Cargo with the exact existing argv and status.
pass_log="${FIXTURE_ROOT}/pass.calls"
: >"${pass_log}"
run_runner pass 30 0 "${pass_log}" "${FIXTURE_ROOT}/pass.pids" >/dev/null
assert_call_once "${pass_log}" 'test --locked -p blr --features python --no-run'
assert_call_once "${pass_log}" 'test --locked -p blr_sys --features python --no-run'
assert_call_once "${pass_log}" 'test --locked -p blr --features python --test smoke -- --ignored --list'
assert_call_once "${pass_log}" 'test --locked -p blr --features python --test smoke -- --ignored --exact tests::fixture'

failure_log="${FIXTURE_ROOT}/failure.calls"
: >"${failure_log}"
run_runner fail 30 37 "${failure_log}" "${FIXTURE_ROOT}/failure.pids" >/dev/null
assert_call_once "${failure_log}" 'test --locked -p blr --features python --test smoke -- --ignored --exact tests::fixture'

signal_log="${FIXTURE_ROOT}/signal.calls"
: >"${signal_log}"
run_runner signal 30 143 "${signal_log}" "${FIXTURE_ROOT}/signal.pids" >/dev/null
assert_call_once "${signal_log}" 'test --locked -p blr --features python --test smoke -- --ignored --exact tests::fixture'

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
assert_call_once "${hang_log}" 'test --locked -p blr --features python --test smoke -- --ignored --exact tests::fixture'

# Empty discovery cannot masquerade as a successful no-op gate.
empty_log="${FIXTURE_ROOT}/empty.calls"
: >"${empty_log}"
run_runner no-op 30 1 "${empty_log}" "${FIXTURE_ROOT}/empty.pids" >/dev/null
if grep -q -- ' --ignored --exact ' "${empty_log}"; then
  fail "empty inventory unexpectedly launched a selected test"
fi

echo "live test deadline fixture passed"
