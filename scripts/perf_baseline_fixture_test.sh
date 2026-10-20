#!/usr/bin/env bash
# Adversarial mocked-tool fixtures for the performance driver.
#
# The fake cargo below writes a fake probe shell script. No Rust compilation, Blender process, or
# timing measurement is performed; the cases exercise only driver status, artifact, and path rules.
set -euo pipefail
# A commit hook in a linked worktree exports an absolute GIT_DIR and GIT_INDEX_FILE; the
# fixture repositories below must never resolve to the caller's repository.
while IFS= read -r variable; do unset "$variable"; done < <(git rev-parse --local-env-vars)
export PYTHONDONTWRITEBYTECODE=1

# Keep the synthetic repository independent of caller, system, and template Git configuration.
fixture_git() {
  env GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 \
    git -c user.email=fixture@example.invalid -c user.name=perf-fixture "$@"
}

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)
FIXTURE_ROOT=$(mktemp -d "${TMPDIR:-/tmp}/blr-perf-baseline-fixture.XXXXXX")
COMPETING_PID=''
COMPETING_RELEASE_FILE=''

# Release and reap the controlled fake run before removing its scratch tree. The fake probe's
# own bounded wait also terminates if its release signal is unavailable.
# shellcheck disable=SC2329 # invoked indirectly by the EXIT trap below
fixture_cleanup() {
  local status=$?
  if [[ -n "${COMPETING_PID}" ]]; then
    if [[ -n "${COMPETING_RELEASE_FILE}" ]]; then
      : >"${COMPETING_RELEASE_FILE}" 2>/dev/null || true
    fi
    wait "${COMPETING_PID}" 2>/dev/null || true
  fi
  rm -rf -- "${FIXTURE_ROOT}"
  trap - EXIT
  exit "${status}"
}
trap fixture_cleanup EXIT

SYNTHETIC_ROOT="${FIXTURE_ROOT}/repo"
mkdir -p -- "${SYNTHETIC_ROOT}/scripts" "${SYNTHETIC_ROOT}/crates/blr_sys/generated"
cp -- "${SCRIPT_DIR}/perf_baseline.sh" "${SYNTHETIC_ROOT}/scripts/perf_baseline.sh"
cp -- "${SCRIPT_DIR}/perf_samples.py" "${SYNTHETIC_ROOT}/scripts/perf_samples.py"
printf '%s\n' '// synthetic generated fixture' >"${SYNTHETIC_ROOT}/crates/blr_sys/generated/blr.rs"
fixture_git -C "${SYNTHETIC_ROOT}" init -q
fixture_git -C "${SYNTHETIC_ROOT}" add crates scripts
fixture_git -C "${SYNTHETIC_ROOT}" commit -qm fixture

DRIVER="${SYNTHETIC_ROOT}/scripts/perf_baseline.sh"
REPO_ROOT="${SYNTHETIC_ROOT}"
FAKE_BIN="${FIXTURE_ROOT}/bin"
mkdir -p -- "${FAKE_BIN}"
export FAKE_SAMPLE_SCRIPT="${FAKE_BIN}/samples.py"
export FAKE_SOURCE_SCRIPTS="${SYNTHETIC_ROOT}/scripts"
cat >"${FAKE_SAMPLE_SCRIPT}" <<'PYTHON'
import json
import os
import sys
sys.path.insert(0, os.environ["FAKE_SOURCE_SCRIPTS"])
from perf_samples import expected_groups, host_expected_checksum
for (variant, cell), count in expected_groups(sys.argv[1]).items():
    for repetition in range(count):
        print(json.dumps({
            "row": "BLR-PERF-" + sys.argv[1][-2:], "variant": variant, "cell": cell,
            "repetition": repetition, "setup_ns": 3, "op_ns": repetition,
            "checksum": host_expected_checksum(sys.argv[1], variant, cell), "vm_rss_kb": None if os.environ.get("FAKE_PROBE_MODE") == "unavailable" else 100, "vm_hwm_kb": 120,
            "revision": os.environ["BLR_PERF_REVISION"], "dirty": os.environ["BLR_PERF_DIRTY"],
        }))
PYTHON

cat >"${FAKE_BIN}/cargo" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail

printf '%s\n' "$@" >>"${FAKE_CARGO_LOG}"
if [[ "${1:-}" == --version ]]; then
  printf '%s\n' 'cargo 0.0.0-perf-fixture'
  exit 0
fi
[[ "${1:-}" == build ]] || exit 91

if [[ "${FAKE_CARGO_MODE:-success}" == build-fail ]]; then
  printf '%s\n' 'fixture build failure' >&2
  exit 37
fi

mkdir -p -- "${CARGO_TARGET_DIR}/release/examples"
cat >"${CARGO_TARGET_DIR}/release/examples/perf_probe" <<'PROBE'
#!/usr/bin/env bash
set -euo pipefail

case "${FAKE_PROBE_MODE:-success}" in
  success | unavailable)
    python3 "${FAKE_SAMPLE_SCRIPT}" "$1"
    ;;
  invalid)
    printf '%s\n' '{"fixture":"invalid"}'
    ;;
  incomplete)
    python3 "${FAKE_SAMPLE_SCRIPT}" "$1" | sed '$d'
    ;;
  partial)
    printf '%s\n' '{"fixture":"partial"}'
    printf '%s\n' 'fixture probe stderr' >&2
    exit 43
    ;;
  controlled)
    : >"${FAKE_PROBE_READY_FILE}"
    for ((probe_tick = 0; probe_tick < 1000; probe_tick++)); do
      [[ -e "${FAKE_PROBE_RELEASE_FILE}" ]] && break
      sleep 0.01
    done
    [[ -e "${FAKE_PROBE_RELEASE_FILE}" ]] || exit 93
    python3 "${FAKE_SAMPLE_SCRIPT}" "$1"
    ;;
  *)
    printf '%s\n' "unknown fake probe mode: ${FAKE_PROBE_MODE}" >&2
    exit 92
    ;;
esac
PROBE
chmod +x -- "${CARGO_TARGET_DIR}/release/examples/perf_probe"
EOF
chmod +x -- "${FAKE_BIN}/cargo"
cat >"${FAKE_BIN}/rmdir" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
target=${!#}
case "${target}" in
  *.blr-perf-lock)
    printf '%s\n' "${target}" >>"${FAKE_RMDIR_LOG}"
    case "${FAKE_RMDIR_MODE:-real}" in
      noop) exit 0 ;;
      fail) exit 73 ;;
    esac
    ;;
esac
exec /usr/bin/rmdir "$@"
EOF
chmod +x -- "${FAKE_BIN}/rmdir"

expect_status() {
  local label=$1
  local expected=$2
  local mode=$3
  local probe_mode=$4
  local output=$5
  local target=${6:-}
  local stdout_file="${FIXTURE_ROOT}/${label}.stdout"
  local stderr_file="${FIXTURE_ROOT}/${label}.stderr"
  local cargo_log="${FIXTURE_ROOT}/${label}.cargo.log"
  local rmdir_log="${FIXTURE_ROOT}/${label}.rmdir.log"
  local status

  : >"${rmdir_log}"
  if FAKE_CARGO_MODE="${mode}" FAKE_PROBE_MODE="${probe_mode}" PERF_TARGET_DIR="${target}" \
    FAKE_CARGO_LOG="${cargo_log}" FAKE_RMDIR_LOG="${rmdir_log}" \
    FAKE_RMDIR_MODE="${FAKE_RMDIR_MODE:-real}" PATH="${FAKE_BIN}:${PATH}" \
    bash "${DRIVER}" perf06 "${output}" >"${stdout_file}" 2>"${stderr_file}"; then
    status=0
  else
    status=$?
  fi
  if [[ "${status}" != "${expected}" ]]; then
    printf '%s: expected exit %s, got %s\n' "${label}" "${expected}" "${status}" >&2
    cat -- "${stdout_file}" "${stderr_file}" >&2
    exit 1
  fi
}

wait_for_path() {
  local path=$1
  local tick
  for ((tick = 0; tick < 200; tick++)); do
    [[ -e "${path}" ]] && return 0
    sleep 0.01
  done
  printf 'fixture timeout waiting for %s\n' "${path}" >&2
  return 1
}

metadata_has() {
  local output=$1
  local line=$2
  grep -Fqx -- "${line}" "${output}/metadata.txt"
}

success_output="${FIXTURE_ROOT}/success"
expect_status success 0 success success "${success_output}"
metadata_has "${success_output}" 'build_exit=0'
metadata_has "${success_output}" 'probe=ran'
metadata_has "${success_output}" 'probe_exit=0'
metadata_has "${success_output}" 'exit=0'
metadata_has "${success_output}" 'samples=292'
metadata_has "${success_output}" 'validation_exit=0'
metadata_has "${success_output}" 'dirty=0'
[[ -s "${success_output}/summary.json" ]]
[[ "$(wc -l <"${success_output}/samples.jsonl")" == 292 ]]
grep -Fxq -- "artifact: ${success_output}" "${FIXTURE_ROOT}/success.stdout"
[[ ! -s "${success_output}/stderr.log" ]]
[[ -s "${FIXTURE_ROOT}/success.rmdir.log" ]]
while IFS= read -r lock_path; do
  [[ -n "${lock_path}" && ! -e "${lock_path}" && ! -L "${lock_path}" ]] || {
    echo "normal run left owned lock behind: ${lock_path}" >&2
    exit 1
  }
done <"${FIXTURE_ROOT}/success.rmdir.log"

assert_cleanup_case() {
  local label=$1 expected_status=$2 mode=$3 output=$4 expected_diagnostic=$5
  local lock_path
  FAKE_RMDIR_MODE="${mode}" expect_status "${label}" "${expected_status}" \
    success success "${output}"
  grep -Fq -- "${expected_diagnostic}" "${FIXTURE_ROOT}/${label}.stderr" || {
    echo "${label}: missing cleanup failure diagnostic" >&2
    cat -- "${FIXTURE_ROOT}/${label}.stderr" >&2
    exit 1
  }
  [[ -s "${FIXTURE_ROOT}/${label}.rmdir.log" ]] || {
    echo "${label}: cleanup injection did not reach owned locks" >&2
    exit 1
  }
  while IFS= read -r lock_path; do
    [[ -n "${lock_path}" && -d "${lock_path}" ]] || {
      echo "${label}: expected exact owned lock to remain: ${lock_path}" >&2
      exit 1
    }
    /usr/bin/rmdir -- "${lock_path}"
    [[ ! -e "${lock_path}" && ! -L "${lock_path}" ]] || {
      echo "${label}: fixture left owned lock behind: ${lock_path}" >&2
      exit 1
    }
  done <"${FIXTURE_ROOT}/${label}.rmdir.log"
}

assert_cleanup_case cleanup-rmdir-failure 73 fail \
  "${FIXTURE_ROOT}/cleanup-rmdir-failure" 'failed to remove owned lock directory'
assert_cleanup_case cleanup-rmdir-noop 1 noop \
  "${FIXTURE_ROOT}/cleanup-rmdir-noop" 'owned lock directory remains after cleanup'

primary_cleanup_output="${FIXTURE_ROOT}/primary-cleanup-failure"
FAKE_RMDIR_MODE=fail expect_status primary-cleanup-failure 37 build-fail success \
  "${primary_cleanup_output}"
metadata_has "${primary_cleanup_output}" 'build_exit=37'
grep -Fq -- 'failed to remove owned lock directory' "${FIXTURE_ROOT}/primary-cleanup-failure.stderr"
while IFS= read -r lock_path; do
  [[ -n "${lock_path}" && -d "${lock_path}" ]] || {
    echo "primary failure cleanup fixture lost expected owned lock: ${lock_path}" >&2
    exit 1
  }
  /usr/bin/rmdir -- "${lock_path}"
  [[ ! -e "${lock_path}" && ! -L "${lock_path}" ]]
done <"${FIXTURE_ROOT}/primary-cleanup-failure.rmdir.log"

invalid_output="${FIXTURE_ROOT}/invalid"
expect_status invalid 1 success invalid "${invalid_output}"
metadata_has "${invalid_output}" 'probe_exit=0'
metadata_has "${invalid_output}" 'validation_exit=1'
metadata_has "${invalid_output}" 'exit=1'
[[ ! -e "${invalid_output}/summary.json" ]]
grep -Fqx -- '{"fixture":"invalid"}' "${invalid_output}/samples.jsonl"
grep -Fq -- 'invalid performance samples:' "${invalid_output}/validation.log"

unavailable_output="${FIXTURE_ROOT}/unavailable"
expect_status unavailable 3 success unavailable "${unavailable_output}"
metadata_has "${unavailable_output}" 'probe_exit=0'
metadata_has "${unavailable_output}" 'validation_exit=3'
metadata_has "${unavailable_output}" 'validation=unavailable'
metadata_has "${unavailable_output}" 'exit=3'
[[ ! -e "${unavailable_output}/summary.json" ]]
grep -Fq -- '"vm_rss_kb": null' "${unavailable_output}/samples.jsonl"
grep -Fq -- 'unavailable performance evidence:' "${unavailable_output}/validation.log"

incomplete_output="${FIXTURE_ROOT}/incomplete"
expect_status incomplete 1 success incomplete "${incomplete_output}"
metadata_has "${incomplete_output}" 'probe_exit=0'
metadata_has "${incomplete_output}" 'validation_exit=1'
metadata_has "${incomplete_output}" 'samples=291'
[[ ! -e "${incomplete_output}/summary.json" ]]
grep -Fq -- 'incomplete matrix group' "${incomplete_output}/validation.log"

printf '%s\n' 'diagnostic source change' >"${SYNTHETIC_ROOT}/dirty-fixture.txt"
dirty_output="${FIXTURE_ROOT}/dirty"
expect_status dirty 0 success success "${dirty_output}"
metadata_has "${dirty_output}" 'dirty=1'
metadata_has "${dirty_output}" 'validation_exit=0'
grep -Fq -- 'diagnostic evidence only' "${dirty_output}/metadata.txt"
grep -Fq -- '"dirty": "1"' "${dirty_output}/summary.json"
rm -- "${SYNTHETIC_ROOT}/dirty-fixture.txt"

build_fail_output="${FIXTURE_ROOT}/build-fail"
expect_status build-fail 37 build-fail success "${build_fail_output}"
metadata_has "${build_fail_output}" 'build_exit=37'
metadata_has "${build_fail_output}" 'probe=skipped'
metadata_has "${build_fail_output}" 'probe_exit=skipped'
metadata_has "${build_fail_output}" 'exit=37'
metadata_has "${build_fail_output}" 'samples=0'
grep -Fqx -- 'fixture build failure' "${build_fail_output}/build.log"
[[ -f "${build_fail_output}/stderr.log" && ! -s "${build_fail_output}/stderr.log" ]]
[[ ! -e "${build_fail_output}/target/release/examples/perf_probe" ]]
grep -Fxq -- "artifact: ${build_fail_output}" "${FIXTURE_ROOT}/build-fail.stdout"

probe_fail_output="${FIXTURE_ROOT}/probe-fail"
expect_status probe-fail 43 success partial "${probe_fail_output}"
metadata_has "${probe_fail_output}" 'build_exit=0'
metadata_has "${probe_fail_output}" 'probe=ran'
metadata_has "${probe_fail_output}" 'probe_exit=43'
metadata_has "${probe_fail_output}" 'exit=43'
metadata_has "${probe_fail_output}" 'samples=1'
grep -Fqx -- '{"fixture":"partial"}' "${probe_fail_output}/samples.jsonl"
grep -Fqx -- 'fixture probe stderr' "${probe_fail_output}/stderr.log"
grep -Fxq -- "artifact: ${probe_fail_output}" "${FIXTURE_ROOT}/probe-fail.stdout"

nonempty_output="${FIXTURE_ROOT}/nonempty"
mkdir -p -- "${nonempty_output}"
printf '%s\n' 'caller data' >"${nonempty_output}/sentinel.txt"
expect_status nonempty 1 success success "${nonempty_output}"
grep -Fqx -- 'caller data' "${nonempty_output}/sentinel.txt"
[[ "$(find "${nonempty_output}" -mindepth 1 -maxdepth 1 -printf '%f\n')" == sentinel.txt ]]
[[ ! -e "${FIXTURE_ROOT}/nonempty.cargo.log" ]]

# Target rejection happens after claiming the output. Release our output lock, preserve the
# caller's target data, and never invoke even the fake build.
nonempty_target="${FIXTURE_ROOT}/nonempty-target"
rejected_output="${FIXTURE_ROOT}/rejected-target-output"
mkdir -- "${nonempty_target}"
printf '%s\n' 'caller target data' >"${nonempty_target}/sentinel.txt"
expect_status nonempty-target 1 success success "${rejected_output}" "${nonempty_target}"
grep -Fqx -- 'caller target data' "${nonempty_target}/sentinel.txt"
[[ ! -e "${rejected_output}.blr-perf-lock" ]]
[[ ! -e "${nonempty_target}.blr-perf-lock" ]]
[[ ! -e "${FIXTURE_ROOT}/nonempty-target.cargo.log" ]]
grep -Fxq -- "artifact: ${rejected_output}" "${FIXTURE_ROOT}/nonempty-target.stdout"

owned_target="${FIXTURE_ROOT}/owned-target"
mkdir -- "${owned_target}" "${owned_target}.blr-perf-lock"
printf '%s\n' 'other owner' >"${owned_target}.blr-perf-lock/sentinel.txt"
expect_status owned-target 1 success success "${FIXTURE_ROOT}/owned-target-output" "${owned_target}"
grep -Fqx -- 'other owner' "${owned_target}.blr-perf-lock/sentinel.txt"
[[ ! -e "${FIXTURE_ROOT}/owned-target-output.blr-perf-lock" ]]
[[ ! -e "${FIXTURE_ROOT}/owned-target.cargo.log" ]]

symlink_target="${FIXTURE_ROOT}/symlink-target"
symlink_output="${FIXTURE_ROOT}/symlink-output"
mkdir -p -- "${symlink_target}"
printf '%s\n' 'caller symlink data' >"${symlink_target}/sentinel.txt"
ln -s -- "${symlink_target}" "${symlink_output}"
expect_status symlink 1 success success "${symlink_output}"
grep -Fqx -- 'caller symlink data' "${symlink_target}/sentinel.txt"
[[ -L "${symlink_output}" ]]
[[ ! -e "${FIXTURE_ROOT}/symlink-output.blr-perf-lock" ]]
[[ ! -e "${FIXTURE_ROOT}/symlink.cargo.log" ]]

repo_output="${REPO_ROOT}/.blr-perf-fixture-repository-path-${BASHPID}"
expect_status repository-path 1 success success "${repo_output}"
[[ ! -e "${repo_output}" && ! -L "${repo_output}" ]]
[[ ! -e "${repo_output}.blr-perf-lock" ]]
[[ ! -e "${FIXTURE_ROOT}/repository-path.cargo.log" ]]

# A live first run owns the empty output with its atomic sidecar directory. A second run cannot
# pass the same output through to fake cargo while the first probe is still active.
competing_output="${FIXTURE_ROOT}/competing"
competing_stdout="${FIXTURE_ROOT}/competing-first.stdout"
competing_stderr="${FIXTURE_ROOT}/competing-first.stderr"
competing_log="${FIXTURE_ROOT}/competing-first.cargo.log"
competing_rmdir_log="${FIXTURE_ROOT}/competing-first.rmdir.log"
competing_ready="${FIXTURE_ROOT}/competing.ready"
competing_release="${FIXTURE_ROOT}/competing.release"
COMPETING_RELEASE_FILE="${competing_release}"
if FAKE_CARGO_MODE=success FAKE_PROBE_MODE=controlled PERF_TARGET_DIR='' \
  FAKE_PROBE_READY_FILE="${competing_ready}" FAKE_PROBE_RELEASE_FILE="${competing_release}" \
  FAKE_CARGO_LOG="${competing_log}" FAKE_RMDIR_LOG="${competing_rmdir_log}" \
  PATH="${FAKE_BIN}:${PATH}" bash "${DRIVER}" perf07 "${competing_output}" \
  >"${competing_stdout}" 2>"${competing_stderr}" &
then
  COMPETING_PID=$!
else
  COMPETING_PID=$!
fi
wait_for_path "${competing_ready}"
[[ -d "${competing_output}.blr-perf-lock" ]]
expect_status competing-second 1 success success "${competing_output}"
touch -- "${competing_release}"
if wait "${COMPETING_PID}"; then
  competing_status=0
else
  competing_status=$?
fi
COMPETING_PID=''
[[ "${competing_status}" == 0 ]]
metadata_has "${competing_output}" 'probe_exit=0'
metadata_has "${competing_output}" 'validation_exit=0'
[[ "$(wc -l <"${competing_output}/samples.jsonl")" == 330 ]]
grep -Fxq -- "artifact: ${competing_output}" "${competing_stdout}"

printf '%s\n' 'perf baseline mocked fixture: PASS — status capture, partial artifacts, path guards, and atomic ownership'
