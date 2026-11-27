# shellcheck shell=bash
# Shared per-test invocation for the live-suite runners (sourced, not executed).
# An embedded `bpy` stays bound to its first OS thread, while libtest creates a
# fresh thread for each test. Each ignored test therefore needs its own process.
#
# scripts/run_live_tests.sh (fail-fast runner) and scripts/collect_live_tests.sh
# (failure collector) both run every ignored live test through blr_live_test, so the
# deadline, measurements, private temporary directory, CLI filters and binary discovery
# cannot drift between them. Quarantine and baseline policy stay in
# scripts/live_quarantine.lib.sh.
#
# Source scripts/live_quarantine.lib.sh first: both settings reuse its
# blr__valid_positive_int64 validator.
#
# blr_live_parse_only_filters <repo_root> <runner_name> [args...]
#   Parses repeated --only options into ONLY, then validates names in the repository.
#   The runner name preserves the calling script's usage text.
# blr_live_selected <binary_name>
#   Returns success when the name is covered by ONLY or no filter is active.
# blr_live_run_packages
#   Calls the runner's run_bin <package> <binary> <quarantined:true|false> for each
#   selected integration binary, then that package's lib target. Empty discovery is an error.
#
# blr_live_init <fail_fast:true|false>
#   Validates BLR_LIVE_TEST_TIMEOUT_SECONDS (per-test deadline, default 300) and
#   BLR_LIVE_TEST_JOBS (maximum concurrent single-test processes, default 1) as
#   canonical positive integers, requires GNU coreutils timeout, and probes the
#   peak-RSS helper. Returns 2 for invalid settings and 127 without GNU timeout.
#
# blr_live_test <pkg> <bin> <name> -- <command...>
#   Runs one test command under the deadline: `timeout --verbose --signal=TERM
#   --kill-after=2s <deadline>s <command...>` with TMPDIR set to a fresh private
#   directory that is removed after the process exits. Every test produces one line
#     == live result: <pkg>::<bin>::<name> outcome=<o> status=<s> wall_time=<t>s peak_rss=<r>
#   where outcome is passed, failed, inconclusive, deadline, setup-failed, result-invalid or
#   cleanup-failed; output containing BLR_LIVE_INCONCLUSIVE is reported as inconclusive and
#   fails the run even if the test process exits successfully; status is the raw command
#   status (a passing command whose bookkeeping failed reports 1); wall_time is the elapsed
#   wall clock in seconds; and peak_rss is the largest resident set size of the waited
#   process tree in KiB. peak_rss is `unavailable` when PYO3_PYTHON cannot run the helper below, and is
#   suffixed `(lower-bound)` after a deadline or signal, because killed descendants
#   that were never reaped are not counted. Exceeding the deadline (status 124, or 137
#   after the kill grace) additionally prints, before the result line:
#   `!! live suite: <pkg>::<bin>::<name> — deadline exceeded after <N>s (status <s>)`.
#   With BLR_LIVE_TEST_JOBS=1 the command runs in the foreground with streamed output,
#   exactly one process at a time. With N>1 up to N test processes run concurrently
#   (each still a single test with its own Blender); each one's combined stdout and
#   stderr is captured privately and printed as one contiguous block between
#   `== live output begin/end: <label> ==` markers when it finishes, followed by its
#   result line, so output stays attributable in completion order.
#   Fail-fast mode: once any test fails, no further test starts and blr_live_test
#   returns the first failure's raw status (the first failure observed, in completion
#   order). Tests already in flight are not killed; they finish within their own
#   deadline and are reported (blr_live_abort/blr_live_wait_all), and the run exits
#   with that first status. Triage mode never stops early and always returns 0.
#   When the caller defines blr_live_on_result, it is called in the runner shell for
#   every test as: blr_live_on_result <pkg> <bin> <name> <status> <outcome> <wall> <rss>
#
# blr_live_wait_all
#   Waits for every in-flight test; returns the first failure status in fail-fast mode.
#
# blr_live_abort <status>
#   Waits for every in-flight test (each bounded by its deadline), then exits <status>.
#
# Interrupts: the RSS helper forwards SIGINT, SIGTERM and SIGHUP it receives to the
# deadline wrapper, which forwards them to the test's process group. Background tests
# (N>1) inherit the shell's ignored SIGINT and keep running within their deadline. An
# interrupted run may leave a `blr-live-test.*` directory under TMPDIR for each test
# that was in flight.

# The helper runs under `${PYO3_PYTHON} -I -S`, or `-P -s -S` when isolated mode cannot
# start the interpreter (stdlib only; the image has neither GNU time nor a plain
# python3). It spawns the deadline wrapper, waits for it with wait4, writes ru_maxrss
# (KiB on Linux) and mirrors the wrapper's exit status. SIGPIPE and SIGXFSZ, which
# Python ignores at startup, are restored for the child; signals the runner already
# ignores stay ignored. A child killed by SIGINT is mirrored by re-raising SIGINT so the
# calling shell's interrupt handling still applies.
BLR__LIVE_RSS_HELPER='
import os
import signal
import sys

if sys.argv[1:] == ["--probe"]:
    import resource

    resource.getrusage(resource.RUSAGE_CHILDREN)
    assert callable(os.posix_spawnp) and callable(os.wait4)
    print("blr-live-rss-helper-ok")
    raise SystemExit(0)

result_path, command = sys.argv[1], sys.argv[2:]
child = None
pending = []


def forward(signum, frame):
    if child is None:
        pending.append(signum)
        return
    try:
        os.kill(child, signum)
    except ProcessLookupError:
        pass


for signum in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
    if signal.getsignal(signum) is not signal.SIG_IGN:
        signal.signal(signum, forward)
try:
    child = os.posix_spawnp(
        command[0], command, os.environ, setsigdef=(signal.SIGPIPE, signal.SIGXFSZ)
    )
except OSError as error:
    print(f"blr live RSS helper: cannot start {command[0]}: {error}", file=sys.stderr)
    raise SystemExit(127)
for signum in pending:
    forward(signum, None)
_, wait_status, usage = os.wait4(child, 0)
peak = usage.ru_maxrss // 1024 if sys.platform == "darwin" else usage.ru_maxrss
try:
    with open(result_path, "w", encoding="ascii") as handle:
        handle.write(f"{peak}\n")
except OSError as error:
    print(f"blr live RSS helper: cannot record peak RSS: {error}", file=sys.stderr)
if os.WIFSIGNALED(wait_status):
    signum = os.WTERMSIG(wait_status)
    if signum == signal.SIGINT:
        signal.signal(signum, signal.SIG_DFL)
        os.kill(os.getpid(), signum)
    raise SystemExit(128 + signum)
raise SystemExit(os.WEXITSTATUS(wait_status))
'

blr_live_parse_only_filters() {
  local repo_root="$1" runner_name="$2"
  shift 2
  ONLY=()
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --only)
        [[ $# -ge 2 ]] || { echo "ERROR: --only requires a test-binary name" >&2; return 2; }
        ONLY+=("$2")
        shift 2
        ;;
      *)
        echo "ERROR: unknown argument: $1 (usage: ${runner_name} [--only <test_binary>]...)" >&2
        return 2
        ;;
    esac
  done
  blr_validate_only_filters "${repo_root}" "${ONLY[@]}"
}

blr_live_selected() {
  local name="$1" selected_name
  [[ ${#ONLY[@]} -eq 0 ]] && return 0
  for selected_name in "${ONLY[@]}"; do
    [[ "${selected_name}" == "${name}" ]] && return 0
  done
  return 1
}

blr_live_run_packages() {
  local package directory path bin quarantined
  local -a paths=()
  shopt -s nullglob
  for package in blr blr_sys; do
    directory="crates/${package}/tests"
    paths=("${directory}"/*.rs)
    if [[ ${#paths[@]} -eq 0 ]]; then
      echo "ERROR: no test files found under ${directory}/*.rs (wrong CWD or moved dir?)" >&2
      return 1
    fi
    for path in "${paths[@]}"; do
      bin="${path##*/}"
      bin="${bin%.rs}"
      blr_live_selected "${bin}" || continue
      SELECTED_MATCHED=$((SELECTED_MATCHED + 1))
      quarantined=false
      blr_is_quarantined "${bin}" && quarantined=true
      run_bin "${package}" "${bin}" "${quarantined}" || return $?
    done
    if blr_live_selected lib; then
      SELECTED_MATCHED=$((SELECTED_MATCHED + 1))
      run_bin "${package}" lib false || return $?
    fi
  done
}

blr_live_init() {
  local fail_fast="$1"
  case "${fail_fast}" in
    true|false) ;;
    *) echo "ERROR: blr_live_init requires true or false" >&2; return 2 ;;
  esac
  if ! declare -F blr__valid_positive_int64 >/dev/null; then
    echo "ERROR: source scripts/live_quarantine.lib.sh before scripts/live_runner.lib.sh" >&2
    return 2
  fi
  BLR__LIVE_FAIL_FAST="${fail_fast}"
  # Keep each native test bounded while allowing substantial headroom for slower
  # environments. Compilation and enumeration remain outside this per-test deadline.
  BLR_LIVE_TEST_TIMEOUT_SECONDS="${BLR_LIVE_TEST_TIMEOUT_SECONDS:-300}"
  if ! blr__valid_positive_int64 "${BLR_LIVE_TEST_TIMEOUT_SECONDS}"; then
    echo "ERROR: BLR_LIVE_TEST_TIMEOUT_SECONDS must be a positive base-10 integer without leading zeroes" >&2
    return 2
  fi
  BLR_LIVE_TEST_JOBS="${BLR_LIVE_TEST_JOBS:-1}"
  if ! blr__valid_positive_int64 "${BLR_LIVE_TEST_JOBS}"; then
    echo "ERROR: BLR_LIVE_TEST_JOBS must be a positive base-10 integer without leading zeroes" >&2
    return 2
  fi
  local timeout_version
  if ! timeout_version="$(timeout --version 2>&1)" \
    || [[ "${timeout_version}" != *"coreutils"* ]]; then
    echo "ERROR: the live test runner requires GNU coreutils timeout" >&2
    return 127
  fi
  if (( BLR_LIVE_TEST_JOBS > 1 )) \
    && (( BASH_VERSINFO[0] < 5 || (BASH_VERSINFO[0] == 5 && BASH_VERSINFO[1] < 1) )); then
    echo "ERROR: BLR_LIVE_TEST_JOBS>1 requires bash 5.1 or newer (wait -n -p)" >&2
    return 2
  fi

  # Prefer isolated mode. A relocated interpreter that needs PYTHONHOME (the root image's
  # Blender CPython) falls back to honouring the environment, still without the current
  # directory or user site-packages on sys.path.
  BLR__LIVE_RSS_PYTHON=''
  BLR__LIVE_RSS_FLAGS=()
  local python="${PYO3_PYTHON:-}" probe_output reason='' flags
  if [[ -z "${python}" ]]; then
    reason='PYO3_PYTHON is unset'
  else
    reason="PYO3_PYTHON=${python} cannot run the measurement helper"
    for flags in '-I -S' '-P -s -S'; do
      # shellcheck disable=SC2086 # deliberate word splitting of the fixed flag sets
      if probe_output="$("${python}" ${flags} -c "${BLR__LIVE_RSS_HELPER}" --probe 2>&1)" \
        && [[ "${probe_output}" == blr-live-rss-helper-ok ]]; then
        read -r -a BLR__LIVE_RSS_FLAGS <<<"${flags}"
        BLR__LIVE_RSS_PYTHON="${python}"
        reason=''
        break
      fi
    done
  fi
  if [[ -n "${reason}" ]]; then
    echo "NOTE: per-test peak RSS unavailable (${reason}); results report peak_rss=unavailable"
  fi

  BLR_LIVE_FIRST_FAILURE_STATUS=0
  BLR__LIVE_RUNNING=()
  declare -gA BLR__LIVE_JOB_CTL=() BLR__LIVE_JOB_PKG=() BLR__LIVE_JOB_BIN=() BLR__LIVE_JOB_NAME=()
  BLR__LIVE_INITIALIZED=true
  if (( BLR_LIVE_TEST_JOBS > 1 )); then
    echo "NOTE: BLR_LIVE_TEST_JOBS=${BLR_LIVE_TEST_JOBS} — up to ${BLR_LIVE_TEST_JOBS} single-test processes run concurrently; output is printed per test on completion."
  fi
  return 0
}

# Print the result line, track the first failure and notify the caller.
blr__live_record() {
  local pkg="$1" bin="$2" name="$3" status="$4" outcome="$5" wall="$6" rss="$7"
  local wall_text="${wall}s"
  [[ "${wall}" == unavailable ]] && wall_text=unavailable
  echo "== live result: ${pkg}::${bin}::${name} outcome=${outcome} status=${status} wall_time=${wall_text} peak_rss=${rss}"
  if [[ "${status}" -ne 0 && "${BLR_LIVE_FIRST_FAILURE_STATUS}" -eq 0 ]]; then
    BLR_LIVE_FIRST_FAILURE_STATUS="${status}"
    if [[ "${BLR__LIVE_FAIL_FAST}" == true && ${#BLR__LIVE_RUNNING[@]} -gt 0 ]]; then
      echo "!! live suite: fail-fast after ${pkg}::${bin}::${name} (status ${status}) — no further test starts; ${#BLR__LIVE_RUNNING[@]} in-flight test(s) finish within their deadline and are reported" >&2
    fi
  fi
  if declare -F blr_live_on_result >/dev/null; then
    blr_live_on_result "${pkg}" "${bin}" "${name}" "${status}" "${outcome}" "${wall}" "${rss}"
  fi
  return 0
}

# Run one prepared test command and write "<status> <outcome> <wall> <rss>" to
# <ctl>/result. Returns the raw command status.
blr__live_execute() {
  local ctl="$1" label="$2"
  shift 2
  local started finished status elapsed tenths wall rss outcome peak='' inconclusive=false
  started="${EPOCHREALTIME//[!0-9]/}"
  if [[ -n "${BLR__LIVE_RSS_PYTHON}" ]]; then
    if TMPDIR="${ctl}/tmp" "${BLR__LIVE_RSS_PYTHON}" "${BLR__LIVE_RSS_FLAGS[@]}" -c "${BLR__LIVE_RSS_HELPER}" \
      "${ctl}/rss" timeout --verbose --signal=TERM --kill-after=2s \
      "${BLR_LIVE_TEST_TIMEOUT_SECONDS}s" "$@" >"${ctl}/out" 2>&1; then
      status=0
    else
      status=$?
    fi
  elif TMPDIR="${ctl}/tmp" timeout --verbose --signal=TERM --kill-after=2s \
    "${BLR_LIVE_TEST_TIMEOUT_SECONDS}s" "$@" >"${ctl}/out" 2>&1; then
    status=0
  else
    status=$?
  fi
  # The test's output goes to its own file so it can be scanned; the caller's stdout is the
  # terminal (one job) or the job's log (parallel), which this then receives in full.
  if ! cat -- "${ctl}/out"; then
    echo "!! live suite: ${label} — captured output could not be printed" >&2
    [[ "${status}" -ne 0 ]] || status=1
  fi
  if grep -Fq -- 'BLR_LIVE_INCONCLUSIVE' "${ctl}/out"; then
    inconclusive=true
    if [[ "${status}" -eq 0 ]]; then
      status=1
    fi
    echo "!! live suite: ${label} — test output contains BLR_LIVE_INCONCLUSIVE" >&2
  fi
  finished="${EPOCHREALTIME//[!0-9]/}"
  # EPOCHREALTIME is seconds plus six microsecond digits around a locale-specific
  # radix character; its digits are therefore an exact microsecond count.
  elapsed=$((10#${finished} - 10#${started}))
  (( elapsed >= 0 )) || elapsed=0
  tenths=$(((elapsed + 50000) / 100000))
  wall="$((tenths / 10)).$((tenths % 10))"
  rss=unavailable
  if [[ -n "${BLR__LIVE_RSS_PYTHON}" && -f "${ctl}/rss" ]] \
    && IFS= read -r peak <"${ctl}/rss" && [[ "${peak}" =~ ^[0-9]+$ ]]; then
    rss="${peak}KiB"
    if [[ "${status}" -eq 124 || "${status}" -gt 128 ]]; then
      rss+='(lower-bound)'
    fi
  fi
  # timeout reports 124 (TERM) or 137 (KILL after the grace period), but a test can exit
  # with either status on its own (an OOM kill is 137); only a run that reached its
  # deadline is a deadline failure.
  if [[ "${inconclusive}" == true ]]; then
    outcome=inconclusive
  else case "${status}" in
    0) outcome=passed ;;
    124|137)
      if (( elapsed >= BLR_LIVE_TEST_TIMEOUT_SECONDS * 1000000 )); then
        outcome=deadline
        echo "!! live suite: ${label} — deadline exceeded after ${BLR_LIVE_TEST_TIMEOUT_SECONDS}s (status ${status})" >&2
      else
        outcome=failed
      fi
      ;;
    *) outcome=failed ;;
  esac
  fi
  if ! printf '%s %s %s %s\n' "${status}" "${outcome}" "${wall}" "${rss}" >"${ctl}/result"; then
    echo "!! live suite: ${label} — cannot write the result record" >&2
  fi
  return "${status}"
}

# Collect a finished test: print its captured output (parallel), remove its private
# directory exactly once, verify removal, and record the result.
blr__live_finish() {
  local pkg="$1" bin="$2" name="$3" ctl="$4" job_status="$5" parallel="$6"
  local label="${pkg}::${bin}::${name}"
  local status='' outcome='' wall='' rss='' extra=''
  if [[ -f "${ctl}/result" ]] \
    && IFS=' ' read -r status outcome wall rss extra <"${ctl}/result" \
    && [[ "${status}" =~ ^[0-9]+$ && -n "${outcome}" && -n "${rss}" && -z "${extra}" \
      && "${wall}" =~ ^[0-9]+[.][0-9]$ ]]; then
    if [[ "${status}" -ne "${job_status}" ]]; then
      echo "!! live suite: ${label} — result record status ${status} disagrees with process status ${job_status}" >&2
      status="${job_status}"
      [[ "${status}" -ne 0 ]] || status=1
      outcome=result-invalid
    fi
  else
    echo "!! live suite: ${label} — result record missing or malformed (process status ${job_status})" >&2
    status="${job_status}"
    [[ "${status}" -ne 0 ]] || status=1
    outcome=result-invalid
    wall=unavailable
    rss=unavailable
  fi
  if [[ "${parallel}" == true ]]; then
    echo "== live output begin: ${label} =="
    if ! cat -- "${ctl}/log"; then
      echo "!! live suite: ${label} — captured output could not be printed" >&2
      [[ "${status}" -ne 0 ]] || { status=1; outcome=result-invalid; }
    fi
    echo "== live output end: ${label} =="
  fi
  rm -rf -- "${ctl}"
  if [[ -e "${ctl}" ]]; then
    echo "!! live suite: ${label} — private temporary directory ${ctl} was not removed" >&2
    [[ "${status}" -ne 0 ]] || status=1
    outcome=cleanup-failed
  fi
  blr__live_record "${pkg}" "${bin}" "${name}" "${status}" "${outcome}" "${wall}" "${rss}"
}

blr__live_complete() {
  local pid="$1" job_status="$2" running=() other
  for other in "${BLR__LIVE_RUNNING[@]}"; do
    [[ "${other}" == "${pid}" ]] || running+=("${other}")
  done
  BLR__LIVE_RUNNING=("${running[@]}")
  blr__live_finish "${BLR__LIVE_JOB_PKG[${pid}]}" "${BLR__LIVE_JOB_BIN[${pid}]}" \
    "${BLR__LIVE_JOB_NAME[${pid}]}" "${BLR__LIVE_JOB_CTL[${pid}]}" "${job_status}" true
  unset "BLR__LIVE_JOB_CTL[${pid}]" "BLR__LIVE_JOB_PKG[${pid}]" \
    "BLR__LIVE_JOB_BIN[${pid}]" "BLR__LIVE_JOB_NAME[${pid}]"
}

# Collect every job whose completion marker exists without blocking on the others, in
# completion order (the marker's finish stamp; ties by PID, unreadable stamps last), so the
# first recorded failure is the first that happened. Returns 0 when a job was collected.
blr__live_reap_finished() {
  local pid status stamp finished=() sorted
  for pid in "${BLR__LIVE_RUNNING[@]}"; do
    [[ -e "${BLR__LIVE_JOB_CTL[${pid}]}/done" ]] || continue
    stamp=''
    IFS= read -r stamp <"${BLR__LIVE_JOB_CTL[${pid}]}/done" || :
    [[ "${stamp}" =~ ^[0-9]+$ ]] || stamp=99999999999999999
    finished+=("${stamp} ${pid}")
  done
  [[ ${#finished[@]} -gt 0 ]] || return 1
  # Command substitution, not process substitution: a later `wait -n` must not observe it.
  sorted="$(printf '%s\n' "${finished[@]}" | sort -k1,1n -k2,2n)"
  while read -r stamp pid; do
    if wait "${pid}"; then status=0; else status=$?; fi
    blr__live_complete "${pid}" "${status}"
  done <<<"${sorted}"
  return 0
}

# Block until at least one in-flight job has finished and collect it.
blr__live_wait_one() {
  [[ ${#BLR__LIVE_RUNNING[@]} -gt 0 ]] || return 0
  blr__live_reap_finished && return 0
  local pid='' status
  if wait -n -p pid; then status=0; else status=$?; fi
  if [[ -n "${pid}" && -n "${BLR__LIVE_JOB_CTL[${pid}]+set}" ]]; then
    blr__live_complete "${pid}" "${status}"
    return 0
  fi
  # wait -n reported no tracked job: collect every tracked job explicitly rather
  # than lose its status.
  for pid in "${BLR__LIVE_RUNNING[@]}"; do
    if wait "${pid}"; then status=0; else status=$?; fi
    blr__live_complete "${pid}" "${status}"
  done
  return 0
}

blr_live_wait_all() {
  while [[ ${#BLR__LIVE_RUNNING[@]} -gt 0 ]]; do
    blr__live_wait_one
  done
  if [[ "${BLR__LIVE_FAIL_FAST}" == true ]]; then
    return "${BLR_LIVE_FIRST_FAILURE_STATUS}"
  fi
  return 0
}

blr_live_abort() {
  local status="$1"
  if [[ ${#BLR__LIVE_RUNNING[@]} -gt 0 ]]; then
    echo "!! live suite: stopping with status ${status} — waiting for ${#BLR__LIVE_RUNNING[@]} in-flight test(s) to finish within their deadline" >&2
    while [[ ${#BLR__LIVE_RUNNING[@]} -gt 0 ]]; do
      blr__live_wait_one
    done
  fi
  exit "${status}"
}

blr_live_test() {
  local pkg="$1" bin="$2" name="$3" separator="${4:-}"
  if [[ "${BLR__LIVE_INITIALIZED:-}" != true || "${separator}" != -- || $# -lt 5 ]]; then
    echo "ERROR: usage: blr_live_test <pkg> <bin> <name> -- <command...> after blr_live_init" >&2
    return 2
  fi
  shift 4
  local label="${pkg}::${bin}::${name}" ctl status
  if [[ "${BLR__LIVE_FAIL_FAST}" == true ]]; then
    blr__live_reap_finished || :
    [[ "${BLR_LIVE_FIRST_FAILURE_STATUS}" -eq 0 ]] || return "${BLR_LIVE_FIRST_FAILURE_STATUS}"
  fi
  while [[ ${#BLR__LIVE_RUNNING[@]} -ge ${BLR_LIVE_TEST_JOBS} ]]; do
    blr__live_wait_one
    if [[ "${BLR__LIVE_FAIL_FAST}" == true && "${BLR_LIVE_FIRST_FAILURE_STATUS}" -ne 0 ]]; then
      return "${BLR_LIVE_FIRST_FAILURE_STATUS}"
    fi
  done

  echo "-- ${bin}::${name}"
  if ! ctl="$(mktemp -d -t blr-live-test.XXXXXXXX)" || [[ ! -d "${ctl}" ]]; then
    echo "!! live suite: ${label} — cannot create a private temporary directory" >&2
    blr__live_record "${pkg}" "${bin}" "${name}" 1 setup-failed unavailable unavailable
  elif ! mkdir -m 0700 -- "${ctl}/tmp"; then
    echo "!! live suite: ${label} — cannot create private TMPDIR under ${ctl}" >&2
    blr__live_finish "${pkg}" "${bin}" "${name}" "${ctl}" 1 false
  elif [[ "${BLR_LIVE_TEST_JOBS}" -eq 1 ]]; then
    if blr__live_execute "${ctl}" "${label}" "$@"; then status=0; else status=$?; fi
    blr__live_finish "${pkg}" "${bin}" "${name}" "${ctl}" "${status}" false
  else
    (
      if blr__live_execute "${ctl}" "${label}" "$@"; then status=0; else status=$?; fi
      printf '%s\n' "${EPOCHREALTIME//[!0-9]/}" >"${ctl}/done"
      exit "${status}"
    ) >"${ctl}/log" 2>&1 &
    local pid=$!
    BLR__LIVE_RUNNING+=("${pid}")
    BLR__LIVE_JOB_CTL[${pid}]="${ctl}"
    BLR__LIVE_JOB_PKG[${pid}]="${pkg}"
    BLR__LIVE_JOB_BIN[${pid}]="${bin}"
    BLR__LIVE_JOB_NAME[${pid}]="${name}"
  fi
  if [[ "${BLR__LIVE_FAIL_FAST}" == true ]]; then
    return "${BLR_LIVE_FIRST_FAILURE_STATUS}"
  fi
  return 0
}
