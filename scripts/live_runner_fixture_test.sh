#!/usr/bin/env bash
# Deterministic host fixture for the live-runner evidence contract.
#
# This never needs Blender: a fake cargo executable supplies compile, list, and
# test outcomes to both runner entrypoints.
set -euo pipefail
unset BASH_ENV ENV CDPATH FAKE_AWK_MODE FAKE_AWK_STATUS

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
  [[ -z "${FAKE_LIB_LIST_DELAY:-}" || " $* " != *" --lib "* ]] || sleep "${FAKE_LIB_LIST_DELAY}"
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
all_args="$*"
test_name="${all_args##* --exact }"
test_name="${test_name%% *}"
# Attributable per-test output: the runner must keep this line with its own test.
printf 'fake test output for %s\n' "${test_name}"
# Like libtest, a passing test's own output reaches the runner only under --nocapture.
if [[ "${FAKE_INCONCLUSIVE:-}" == 1 && " $* " == *" --nocapture "* ]]; then
  printf 'fixture: before the marker\n'
  printf 'BLR_LIVE_INCONCLUSIVE: fixture evidence unavailable\n'
fi
if [[ -n "${FAKE_TMPDIR_LOG:-}" ]]; then
  printf '%s %s\n' "${test_name}" "${TMPDIR:-}" >>"${FAKE_TMPDIR_LOG}"
  [[ -d "${TMPDIR:-}" ]] || exit 61
  : >"${TMPDIR}/written-by-test" || exit 62
fi
if [[ -n "${FAKE_RENDEZVOUS:-}" ]]; then
  # tests::first can only pass while tests::second runs concurrently.
  if [[ "${test_name}" == tests::second ]]; then
    : >"${FAKE_RENDEZVOUS}/second.started"
  elif [[ "${test_name}" == tests::first ]]; then
    for _ in $(seq 1 100); do
      [[ -e "${FAKE_RENDEZVOUS}/second.started" ]] && exit 0
      sleep 0.1
    done
    exit 55
  fi
fi
if [[ -n "${FAKE_SLEEP_NAME:-}" && "${test_name}" == "${FAKE_SLEEP_NAME}" ]]; then
  sleep "${FAKE_SLEEP_SECONDS:-2}"
fi
if [[ -n "${FAKE_LATE_FAIL_NAME:-}" && " $* " == *" --exact ${FAKE_LATE_FAIL_NAME} "* ]]; then
  sleep "${FAKE_LATE_FAIL_DELAY}"
  exit "${FAKE_LATE_FAIL_STATUS}"
fi
if [[ -n "${FAKE_FAIL_NAME:-}" && " $* " == *" --exact ${FAKE_FAIL_NAME} "* ]]; then
  [[ -z "${FAKE_FAIL_DELAY:-}" ]] || sleep "${FAKE_FAIL_DELAY}"
  exit "${FAKE_FAIL_STATUS:-${FAKE_TEST_STATUS:-37}}"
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
      FAKE_INCONCLUSIVE="${FAKE_INCONCLUSIVE:-}" \
      FAKE_FAIL_NAME="${FAKE_FAIL_NAME:-}" \
      FAKE_FAIL_DELAY="${FAKE_FAIL_DELAY:-}" \
      FAKE_FAIL_STATUS="${FAKE_FAIL_STATUS:-}" \
      FAKE_LATE_FAIL_NAME="${FAKE_LATE_FAIL_NAME:-}" \
      FAKE_LATE_FAIL_DELAY="${FAKE_LATE_FAIL_DELAY:-1}" \
      FAKE_LATE_FAIL_STATUS="${FAKE_LATE_FAIL_STATUS:-41}" \
      FAKE_LIB_LIST_DELAY="${FAKE_LIB_LIST_DELAY:-}" \
      FAKE_AWK_MODE="${FAKE_AWK_MODE:-}" \
      FAKE_AWK_STATUS="${FAKE_AWK_STATUS:-43}" \
      FAKE_SED_MODE="${FAKE_SED_MODE:-}" \
      FAKE_SED_STATUS="${FAKE_SED_STATUS:-47}" \
      FAKE_CALL_LOG="${FAKE_CALL_LOG:-}" \
      FAKE_TMPDIR_LOG="${FAKE_TMPDIR_LOG:-}" \
      FAKE_RENDEZVOUS="${FAKE_RENDEZVOUS:-}" \
      FAKE_SLEEP_NAME="${FAKE_SLEEP_NAME:-}" \
      FAKE_SLEEP_SECONDS="${FAKE_SLEEP_SECONDS:-2}" \
      BLR_LIVE_QUARANTINE="${FAKE_QUARANTINE:-}" \
      BLR_LIVE_TEST_JOBS="${FAKE_JOBS:-1}" \
      PYO3_PYTHON="${FAKE_PYO3_PYTHON-${PYO3_PYTHON-}}" \
      TMPDIR="${FAKE_TMPDIR:-${TMPDIR:-/tmp}}" \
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

for jobs in 1 3; do
  for runner in run_live_tests.sh collect_live_tests.sh; do
    unfiltered_log="${FIXTURE_ROOT}/${runner}.${jobs}.calls"
    : >"${unfiltered_log}"
    # The inventory check does not need the peak-RSS helper (covered below).
    FAKE_PYO3_PYTHON='' FAKE_JOBS="${jobs}" FAKE_CALL_LOG="${unfiltered_log}" \
      run_runner_args "${runner}" three 0 >/dev/null
    for call in \
      "test --locked -p blr --features python --test smoke -- --ignored --list" \
      "test --locked -p blr --features python --lib -- --ignored --list" \
      "test --locked -p blr_sys --features python --test runtime_bpy -- --ignored --list" \
      "test --locked -p blr_sys --features python --lib -- --ignored --list" \
      "test --locked -p blr --features python --test smoke -- --ignored --exact tests::first --nocapture" \
      "test --locked -p blr --features python --test smoke -- --ignored --exact tests::second --nocapture" \
      "test --locked -p blr --features python --test smoke -- --ignored --exact tests::third --nocapture" \
      "test --locked -p blr --features python --lib -- --ignored --exact tests::first --nocapture" \
      "test --locked -p blr --features python --lib -- --ignored --exact tests::second --nocapture" \
      "test --locked -p blr --features python --lib -- --ignored --exact tests::third --nocapture" \
      "test --locked -p blr_sys --features python --test runtime_bpy -- --ignored --exact tests::first --nocapture" \
      "test --locked -p blr_sys --features python --test runtime_bpy -- --ignored --exact tests::second --nocapture" \
      "test --locked -p blr_sys --features python --test runtime_bpy -- --ignored --exact tests::third --nocapture" \
      "test --locked -p blr_sys --features python --lib -- --ignored --exact tests::first --nocapture" \
      "test --locked -p blr_sys --features python --lib -- --ignored --exact tests::second --nocapture" \
      "test --locked -p blr_sys --features python --lib -- --ignored --exact tests::third --nocapture"; do
      assert_call_once "${unfiltered_log}" "${call}"
    done
    # Every compile, enumeration and single-test process happens exactly once.
    [[ -z "$(sort "${unfiltered_log}" | uniq -d)" ]] || {
      echo "${runner} BLR_LIVE_TEST_JOBS=${jobs}: duplicated fake cargo call" >&2
      exit 1
    }
  done
done
# Concurrency changes neither the invocation inventory nor its exact argv.
for runner in run_live_tests.sh collect_live_tests.sh; do
  cmp -s <(sort "${FIXTURE_ROOT}/${runner}.1.calls") <(sort "${FIXTURE_ROOT}/${runner}.3.calls") || {
    echo "${runner}: BLR_LIVE_TEST_JOBS=3 invoked a different cargo set than BLR_LIVE_TEST_JOBS=1" >&2
    exit 1
  }
done

fixture_fail() {
  echo "FAIL: $*" >&2
  exit 1
}

# Every test reports outcome, raw status, wall time and peak RSS on one result line.
# Peak RSS needs the stdlib helper under PYO3_PYTHON and degrades to `unavailable`
# (with a visible note) instead of failing the run when no interpreter can run it.
rss_python="${PYO3_PYTHON:-}"
if [[ -z "${rss_python}" ]] || ! "${rss_python}" -I -S -c 'import resource' >/dev/null 2>&1; then
  rss_python="$(type -P python3)" || rss_python=''
fi
if [[ -n "${rss_python}" ]]; then
  for runner in run_live_tests.sh collect_live_tests.sh; do
    rss_output="$(FAKE_PYO3_PYTHON="${rss_python}" run_runner "${runner}" one 0)"
    grep -Eqx -- '== live result: blr::smoke::tests::fixture outcome=passed status=0 wall_time=[0-9]+[.][0-9]s peak_rss=[1-9][0-9]*KiB' <<<"${rss_output}" \
      || fixture_fail "${runner}: measured result line missing"$'\n'"${rss_output}"
  done
  # Model the root image's relocated CPython, which needs PYTHONHOME and so cannot run
  # in isolated mode: the helper must fall back instead of reporting unavailable. The
  # fallback's -P needs Python 3.11 or newer (the images ship 3.13).
  if "${rss_python}" -P -s -S -c 'import resource' >/dev/null 2>&1; then
    refusing_python="${FIXTURE_ROOT}/isolation-refusing-python"
    {
      printf '%s\n' '#!/usr/bin/env bash'
      # shellcheck disable=SC2016 # literal text of the generated wrapper
      printf '%s\n' '[[ "${1:-}" != -I ]] || exit 1'
      printf 'exec %s "$@"\n' "${rss_python@Q}"
    } >"${refusing_python}"
    chmod 0755 "${refusing_python}"
    rss_output="$(FAKE_PYO3_PYTHON="${refusing_python}" run_runner run_live_tests.sh one 0)"
    grep -Eqx -- '== live result: blr::smoke::tests::fixture outcome=passed status=0 wall_time=[0-9]+[.][0-9]s peak_rss=[1-9][0-9]*KiB' <<<"${rss_output}" \
      || fixture_fail "non-isolated interpreter fallback did not measure peak RSS"$'\n'"${rss_output}"
  else
    echo "SKIP: ${rss_python} has no -P (Python 3.11+ required); the non-isolated fallback was not exercised"
  fi
else
  echo "SKIP: no Python interpreter on this host; measured peak RSS not exercised"
fi
for unavailable_python in '' "${FIXTURE_ROOT}/missing-python"; do
  for runner in run_live_tests.sh collect_live_tests.sh; do
    rss_output="$(FAKE_PYO3_PYTHON="${unavailable_python}" run_runner "${runner}" one 0)"
    [[ "${rss_output}" == *'NOTE: per-test peak RSS unavailable ('* ]] \
      || fixture_fail "${runner}: unavailable peak RSS was not announced"
    grep -Eqx -- '== live result: blr::smoke::tests::fixture outcome=passed status=0 wall_time=[0-9]+[.][0-9]s peak_rss=unavailable' <<<"${rss_output}" \
      || fixture_fail "${runner}: unavailable peak RSS did not degrade explicitly"$'\n'"${rss_output}"
  done
done
FAKE_TEST_STATUS=37
rss_output="$(FAKE_PYO3_PYTHON='' run_runner run_live_tests.sh one 37)"
[[ "${rss_output}" == *'== live result: blr::smoke::tests::fixture outcome=failed status=37 wall_time='* ]] \
  || fixture_fail "failed result line missing"
FAKE_TEST_STATUS=0

# A live test that explicitly reports inconclusive evidence fails closed even with exit 0, and
# its whole output survives in both the direct and the parallel (job log) paths.
FAKE_INCONCLUSIVE=1
for jobs in 1 2; do
  for runner in run_live_tests.sh collect_live_tests.sh; do
    inconclusive_output="$(FAKE_JOBS="${jobs}" run_runner "${runner}" one 1)"
    [[ "${inconclusive_output}" == *'fixture: before the marker'* \
      && "${inconclusive_output}" == *'BLR_LIVE_INCONCLUSIVE: fixture evidence unavailable'* ]] \
      || fixture_fail "${runner} BLR_LIVE_TEST_JOBS=${jobs}: inconclusive test output was lost"$'\n'"${inconclusive_output}"
    [[ "${inconclusive_output}" == *'outcome=inconclusive status=1'* ]] \
      || fixture_fail "${runner} BLR_LIVE_TEST_JOBS=${jobs}: inconclusive test result did not fail closed"$'\n'"${inconclusive_output}"
  done
done
unset FAKE_INCONCLUSIVE

# One private TMPDIR per test process, under the runner's TMPDIR, removed afterwards.
for jobs in 1 3; do
  for runner in run_live_tests.sh collect_live_tests.sh; do
    runner_tmp="${FIXTURE_ROOT}/runner-tmp-${runner}-${jobs}"
    tmpdir_log="${FIXTURE_ROOT}/tmpdirs-${runner}-${jobs}"
    mkdir "${runner_tmp}"
    : >"${tmpdir_log}"
    FAKE_PYO3_PYTHON='' FAKE_JOBS="${jobs}" FAKE_TMPDIR="${runner_tmp}" \
      FAKE_TMPDIR_LOG="${tmpdir_log}" run_runner "${runner}" three 0 >/dev/null
    [[ "$(wc -l <"${tmpdir_log}")" -eq 3 ]] || fixture_fail "${runner}: expected three private TMPDIRs"
    [[ "$(cut -d' ' -f2 "${tmpdir_log}" | sort -u | wc -l)" -eq 3 ]] \
      || fixture_fail "${runner} BLR_LIVE_TEST_JOBS=${jobs}: private TMPDIRs were shared"
    while read -r _ private_tmp; do
      [[ "${private_tmp}" == "${runner_tmp}/blr-live-test."*/tmp ]] \
        || fixture_fail "${runner}: private TMPDIR ${private_tmp} is not under the runner TMPDIR"
      [[ ! -e "${private_tmp}" ]] || fixture_fail "${runner}: private TMPDIR ${private_tmp} survived"
    done <"${tmpdir_log}"
    [[ -z "$(find "${runner_tmp}" -mindepth 1 -print -quit)" ]] \
      || fixture_fail "${runner} BLR_LIVE_TEST_JOBS=${jobs}: runner left files in TMPDIR"
  done
done

# BLR_LIVE_TEST_JOBS=2 runs two single-test processes at once: tests::first passes
# only after tests::second has started, so a serial runner cannot pass this.
for runner in run_live_tests.sh collect_live_tests.sh; do
  rendezvous="${FIXTURE_ROOT}/rendezvous-${runner}"
  mkdir "${rendezvous}"
  concurrent_output="$(FAKE_JOBS=2 FAKE_RENDEZVOUS="${rendezvous}" run_runner "${runner}" two 0)"
  [[ "${concurrent_output}" == *'outcome=passed status=0'*'outcome=passed status=0'* ]] \
    || fixture_fail "${runner}: concurrent tests did not both pass"
done

# Parallel output stays attributable: each test's lines sit inside its own block.
FAKE_SLEEP_NAME=tests::first
FAKE_SLEEP_SECONDS=1
block_output="$(FAKE_JOBS=2 run_runner run_live_tests.sh two 0)"
unset FAKE_SLEEP_NAME FAKE_SLEEP_SECONDS
for test_name in tests::first tests::second; do
  block="${block_output#*"== live output begin: blr::smoke::${test_name} =="$'\n'}"
  [[ "${block}" != "${block_output}" ]] || fixture_fail "missing output block for ${test_name}"
  block="${block%%"== live output end: blr::smoke::${test_name} =="*}"
  [[ "${block}" == "fake test output for ${test_name}"$'\n' ]] \
    || fixture_fail "output block for ${test_name} is not attributable: ${block@Q}"
done
[[ "${block_output}" == *"== live output end: blr::smoke::tests::second =="$'\n'"== live result: blr::smoke::tests::second outcome=passed"*"== live output end: blr::smoke::tests::first =="$'\n'"== live result: blr::smoke::tests::first outcome=passed"* ]] \
  || fixture_fail "parallel results were not reported in completion order"

# Fail-fast with N>1: tests::first and tests::second start together; after
# tests::first fails, tests::third never starts; the in-flight tests::second
# finishes, is reported, and the raw first status is kept.
failfast_log="${FIXTURE_ROOT}/failfast.calls"
: >"${failfast_log}"
FAKE_FAIL_NAME=tests::first
FAKE_FAIL_DELAY=1
FAKE_FAIL_STATUS=37
FAKE_SLEEP_NAME=tests::second
FAKE_SLEEP_SECONDS=3
failfast_output="$(FAKE_JOBS=2 FAKE_CALL_LOG="${failfast_log}" run_runner run_live_tests.sh three 37)"
unset FAKE_FAIL_NAME FAKE_FAIL_DELAY FAKE_FAIL_STATUS FAKE_SLEEP_NAME FAKE_SLEEP_SECONDS
assert_call_once "${failfast_log}" "test --locked -p blr --features python --test smoke -- --ignored --exact tests::first --nocapture"
assert_call_once "${failfast_log}" "test --locked -p blr --features python --test smoke -- --ignored --exact tests::second --nocapture"
if grep -Fq -- '--exact tests::third' "${failfast_log}"; then
  fixture_fail "fail-fast started a test after the first failure"
fi
[[ "${failfast_output}" == *'== live result: blr::smoke::tests::first outcome=failed status=37'* ]] \
  || fixture_fail "first failure was not reported"
[[ "${failfast_output}" == *'!! live suite: fail-fast after blr::smoke::tests::first (status 37) — no further test starts; 1 in-flight test(s) finish within their deadline and are reported'* ]] \
  || fixture_fail "fail-fast drain policy was not announced"
[[ "${failfast_output}" == *'== live result: blr::smoke::tests::second outcome=passed status=0'* ]] \
  || fixture_fail "in-flight test was not drained and reported"
[[ "${failfast_output}" != *'all ignored tests passed'* ]] || fixture_fail "fail-fast run claimed success"

# Jobs that both finish while the runner is busy elsewhere (here: a slow enumeration of
# the next binary) are collected in completion order, not launch order: tests::second
# fails first (status 42) although tests::first (status 41) was launched first, so the
# run keeps 42 and reports tests::second first.
for runner in run_live_tests.sh collect_live_tests.sh; do
  FAKE_LATE_FAIL_NAME=tests::first
  FAKE_LATE_FAIL_DELAY=1
  FAKE_LATE_FAIL_STATUS=41
  FAKE_FAIL_NAME=tests::second
  FAKE_FAIL_STATUS=42
  FAKE_LIB_LIST_DELAY=3
  order_output="$(FAKE_PYO3_PYTHON='' FAKE_JOBS=2 \
    run_runner_args "${runner}" two 42 --only smoke --only lib)" \
    || fixture_fail "${runner}: the first completed failure did not decide the run status"
  unset FAKE_LATE_FAIL_NAME FAKE_LATE_FAIL_DELAY FAKE_LATE_FAIL_STATUS FAKE_FAIL_NAME \
    FAKE_FAIL_STATUS FAKE_LIB_LIST_DELAY
  [[ "${order_output}" == *'== live result: blr::smoke::tests::second outcome=failed status=42'*'== live result: blr::smoke::tests::first outcome=failed status=41'* ]] \
    || fixture_fail "${runner}: finished jobs were not collected in completion order"$'\n'"${order_output}"
done

# The collector keeps going with N>1 and summarizes every test.
FAKE_FAIL_NAME=tests::second
FAKE_FAIL_STATUS=37
collector_output="$(FAKE_JOBS=3 run_runner collect_live_tests.sh three 37)"
unset FAKE_FAIL_NAME FAKE_FAIL_STATUS
[[ "${collector_output}" == *'LIVE SUMMARY: 2 passed, 1 failed, 0 quarantined test(s)'* ]] \
  || fixture_fail "parallel collector summary is wrong"
[[ "${collector_output}" == *'FAILED: blr::smoke::tests::second'* ]] \
  || fixture_fail "parallel collector lost the failing test"
[[ "${collector_output}" =~ "blr::smoke"[[:space:]]+"status=failed"[[:space:]]+"discovered=  3 passed=  2 failed=  1" ]] \
  || fixture_fail "parallel collector category status is wrong"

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

echo "live runner fixture passed"
