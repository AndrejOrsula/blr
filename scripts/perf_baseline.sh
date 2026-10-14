#!/usr/bin/env bash
#
# Driver for the `BLR-PERF-*` measurement program.
#
# This script is NOT a gate. No workflow, hook, or production script may call it: `perf_contract.rs`
# asserts that, because a measurement that can run inside a gate stops being evidence and starts
# being cost. The repository's mocked fixture may invoke it with fake tools solely to exercise
# failure and output-safety contracts. Run it by hand and read the
# artifact it names.
#
# It captures a bounded subset of the R5 metadata beside every sample: revision, worktree
# cleanliness, toolchain and CPU identity, the exact command line, and the raw JSONL. Full R5
# acceptance also needs image identity, fresh-process coverage, and cleanup evidence;
# this driver does not claim those. Valid complete samples receive a separate statistics summary.
# A dirty worktree is recorded as such and its artifact is
# diagnostic evidence only.
#
# Usage: scripts/perf_baseline.sh <perf06|perf07> [output-directory]
set -euo pipefail

usage() {
  echo "usage: $0 <perf06|perf07> [output-directory]" >&2
  exit 2
}

fail() {
  echo "ERROR: $*" >&2
  exit 1
}

if (($# < 1 || $# > 2)); then
  usage
fi

ROW=$1
case "${ROW}" in
  perf06 | perf07) ;;
  *)
    usage
    ;;
esac

SCRIPT_PATH=$(readlink -f -- "${BASH_SOURCE[0]}")
SCRIPT_DIR=$(cd -- "$(dirname -- "${SCRIPT_PATH}")" && pwd -P)
REPO_ROOT=$(cd -- "${SCRIPT_DIR}/.." && pwd -P)
cd -- "${REPO_ROOT}"

# Discover validator prerequisites before spending any work on the build or probe.
command -v python3 >/dev/null || fail "python3 is required for sample validation"
python3 "${SCRIPT_DIR}/perf_samples.py" --help >/dev/null ||
  fail "sample validator is unavailable"

same_or_descendant() {
  local path=$1
  local parent=$2
  [[ "${path}" == "${parent}" || "${path}" == "${parent}/"* ]]
}

# Reject symlinked path components before mkdir, stale-entry inspection, or a tool write. A path
# alias could otherwise make the empty-directory check and later writes refer to different trees.
reject_symlink_components() {
  local path=$1
  local remainder=${path#/}
  local component=/
  local part
  while [[ -n "${remainder}" ]]; do
    if [[ "${remainder}" == */* ]]; then
      part=${remainder%%/*}
      remainder=${remainder#*/}
    else
      part=${remainder}
      remainder=
    fi
    [[ -z "${part}" || "${part}" == . ]] && continue
    [[ "${part}" != .. ]] || fail "path must not contain a parent component: ${path@Q}"
    component="${component%/}/${part}"
    [[ ! -L "${component}" ]] || fail "path must not contain a symlink: ${component}"
  done
}

absolute_path() {
  local value=$1
  if [[ "${value}" = /* ]]; then
    printf '%s\n' "${value}"
  else
    printf '%s/%s\n' "${REPO_ROOT}" "${value}"
  fi
}

reject_external_path() {
  local path=$1
  [[ "${path}" != / ]] || fail "refusing filesystem root as output directory"
  if same_or_descendant "${path}" "${REPO_ROOT}"; then
    fail "path must be outside the repository: ${path}"
  fi
}

ensure_parent_directory() {
  local path=$1
  local parent
  parent=$(dirname -- "${path}")
  reject_symlink_components "${parent}"
  if [[ ! -e "${parent}" ]]; then
    mkdir -p -- "${parent}" || fail "failed to create path parent: ${parent}"
  fi
  [[ -d "${parent}" && ! -L "${parent}" ]] ||
    fail "path parent is not a real directory: ${parent}"
  reject_symlink_components "${parent}"
}

assert_empty_directory() {
  local path=$1
  local label=$2
  local stale_entry
  if stale_entry=$(find "${path}" -mindepth 1 -maxdepth 1 -print -quit); then
    :
  else
    local find_status=$?
    fail "failed to inspect ${label}: ${path} (exit ${find_status})"
  fi
  [[ -z "${stale_entry}" ]] ||
    fail "${label} must be empty (stale entry: ${stale_entry})"
}

OWNER_LOCKS=()
claim_lock() {
  local path=$1
  local label=$2
  local lock_path="${path}.blr-perf-lock"

  reject_symlink_components "${lock_path}"
  [[ ! -e "${lock_path}" && ! -L "${lock_path}" ]] ||
    fail "${label} is already owned by another run: ${path}"
  if mkdir -- "${lock_path}"; then
    OWNER_LOCKS+=("${lock_path}")
  else
    fail "could not atomically claim ${label}: ${path}"
  fi
}

claim_owned_directory() {
  local path=$1
  local label=$2
  local existed=0

  reject_symlink_components "${path}"
  if [[ -e "${path}" || -L "${path}" ]]; then
    existed=1
    [[ -d "${path}" && ! -L "${path}" ]] ||
      fail "${label} is not a real directory: ${path}"
    assert_empty_directory "${path}" "${label}"
  fi
  ensure_parent_directory "${path}"
  claim_lock "${path}" "${label}"

  if ((existed)); then
    [[ -d "${path}" && ! -L "${path}" ]] ||
      fail "${label} changed while being claimed: ${path}"
    assert_empty_directory "${path}" "${label}"
  else
    if [[ -e "${path}" || -L "${path}" ]]; then
      fail "${label} appeared while being claimed: ${path}"
    fi
    mkdir -- "${path}" || fail "failed to create ${label}: ${path}"
  fi

  reject_symlink_components "${path}"
  [[ -d "${path}" && ! -L "${path}" ]] ||
    fail "${label} is not a real directory: ${path}"
}

if (($# == 2)); then
  OUT_ARG=$2
  case "${OUT_ARG}" in
    "" | / | . | ..)
      fail "refusing unsafe output directory: ${OUT_ARG@Q}"
      ;;
  esac
  OUT_DIR=$(absolute_path "${OUT_ARG}")
  reject_symlink_components "${OUT_DIR}"
  OUT_DIR=$(readlink -m -- "${OUT_DIR}")
else
  TMP_ROOT_ARG=${TMPDIR:-/tmp}
  TMP_ROOT=$(absolute_path "${TMP_ROOT_ARG}")
  reject_symlink_components "${TMP_ROOT}"
  TMP_ROOT=$(readlink -m -- "${TMP_ROOT}")
  reject_external_path "${TMP_ROOT}"
  [[ -d "${TMP_ROOT}" && ! -L "${TMP_ROOT}" ]] ||
    fail "temporary output parent is not a real directory: ${TMP_ROOT}"
  OUT_DIR=$(mktemp -d "${TMP_ROOT%/}/blr-perf-${ROW}.XXXXXX") ||
    fail "failed to create temporary output directory"
fi
reject_external_path "${OUT_DIR}"

if [[ -n "${PERF_TARGET_DIR:-}" ]]; then
  PERF_TARGET_DIR=$(absolute_path "${PERF_TARGET_DIR}")
else
  PERF_TARGET_DIR="${OUT_DIR}/target"
fi
reject_symlink_components "${PERF_TARGET_DIR}"
PERF_TARGET_DIR=$(readlink -m -- "${PERF_TARGET_DIR}")
reject_external_path "${PERF_TARGET_DIR}"
[[ "${PERF_TARGET_DIR}" != "${OUT_DIR}" ]] ||
  fail "Cargo target directory must differ from output directory"
if same_or_descendant "${OUT_DIR}" "${PERF_TARGET_DIR}"; then
  fail "Cargo target directory must not contain the output directory: ${PERF_TARGET_DIR}"
fi

# Both directories are caller-visible artifacts. They must be new or empty, and their sidecar
# directory is claimed with mkdir so two runs cannot pass the check and then overwrite one another.
ARTIFACT_PATH=''
REPORT_ARTIFACT=0

# shellcheck disable=SC2329 # invoked indirectly by the EXIT trap below
cleanup() {
  local original_status=$? cleanup_status=0 status
  local lock_path
  trap - EXIT
  if ((REPORT_ARTIFACT)); then
    printf 'artifact: %s\n' "${ARTIFACT_PATH}" || true
  fi
  for lock_path in "${OWNER_LOCKS[@]}"; do
    if rmdir -- "${lock_path}" 2>/dev/null; then
      :
    else
      status=$?
      echo "ERROR: failed to remove owned lock directory ${lock_path} (status ${status})" >&2
      ((cleanup_status != 0)) || cleanup_status=${status}
    fi
    if [[ -e "${lock_path}" || -L "${lock_path}" ]]; then
      echo "ERROR: owned lock directory remains after cleanup: ${lock_path}" >&2
      ((cleanup_status != 0)) || cleanup_status=1
    fi
  done
  ((original_status == 0)) || exit "${original_status}"
  ((cleanup_status == 0)) || exit "${cleanup_status}"
}
trap cleanup EXIT

claim_owned_directory "${OUT_DIR}" "output directory"
ARTIFACT_PATH=${OUT_DIR}
REPORT_ARTIFACT=1

claim_owned_directory "${PERF_TARGET_DIR}" "Cargo target directory"

REVISION=$(git rev-parse HEAD)
if [[ -n "$(git status --porcelain)" ]]; then
  DIRTY=1
else
  DIRTY=0
fi

# Keep the probe build out of the ordinary target directory: its RUSTFLAGS differ, so sharing one
# directory would invalidate every gate artifact on each switch.
{
  printf 'row=%s\n' "${ROW}"
  printf 'artifact=%s\n' "${ARTIFACT_PATH}"
  printf 'revision=%s\n' "${REVISION}"
  printf 'dirty=%s\n' "${DIRTY}"
  printf 'command='
  printf '%q ' "${0}" "$@"
  printf '\n'
  printf 'profile=release\n'
  printf 'target_dir=%s\n' "${PERF_TARGET_DIR}"
  printf 'rustc=%s\n' "$(rustc --version)"
  printf 'cargo=%s\n' "$(cargo --version)"
  printf 'kernel=%s\n' "$(uname -srm)"
  printf 'cpu=%s\n' "$(grep -m1 '^model name' /proc/cpuinfo | cut -d: -f2- | sed 's/^ *//' || echo unknown)"
  printf 'cores=%s\n' "$(nproc)"
  printf 'generated_sha256=%s\n' "$(sha256sum crates/blr_sys/generated/blr.rs | cut -d' ' -f1)"
} >"${OUT_DIR}/metadata.txt"

if [[ "${DIRTY}" == 1 ]]; then
  echo "NOTE: worktree is dirty; this artifact is diagnostic evidence only, never release evidence." \
    | tee -a "${OUT_DIR}/metadata.txt"
fi

# Create all result files before either command so a build failure still leaves a complete artifact
# directory. The probe's stdout/stderr redirections then preserve partial results on failure.
: >"${OUT_DIR}/samples.jsonl"
: >"${OUT_DIR}/stderr.log"

BUILD_STATUS=0
if CARGO_TARGET_DIR="${PERF_TARGET_DIR}" RUSTFLAGS="--cfg blr_perf_probe" \
  cargo build --release --locked -p blr --example perf_probe \
  >"${OUT_DIR}/build.log" 2>&1; then
  BUILD_STATUS=0
else
  BUILD_STATUS=$?
fi
printf 'build_exit=%s\n' "${BUILD_STATUS}" >>"${OUT_DIR}/metadata.txt"

if ((BUILD_STATUS != 0)); then
  printf 'probe=skipped\nprobe_exit=skipped\nvalidation=skipped\nvalidation_exit=skipped\nexit=%s\nsamples=%s\n' \
    "${BUILD_STATUS}" "$(wc -l <"${OUT_DIR}/samples.jsonl")" >>"${OUT_DIR}/metadata.txt"
  exit "${BUILD_STATUS}"
fi

PROBE_STATUS=0
if BLR_PERF_REVISION="${REVISION}" BLR_PERF_DIRTY="${DIRTY}" \
  "${PERF_TARGET_DIR}/release/examples/perf_probe" "${ROW}" \
  >"${OUT_DIR}/samples.jsonl" 2>"${OUT_DIR}/stderr.log"; then
  PROBE_STATUS=0
else
  PROBE_STATUS=$?
fi
printf 'probe=ran\nprobe_exit=%s\nsamples=%s\n' \
  "${PROBE_STATUS}" "$(wc -l <"${OUT_DIR}/samples.jsonl")" \
  >>"${OUT_DIR}/metadata.txt"
if ((PROBE_STATUS != 0)); then
  printf 'validation=skipped\nvalidation_exit=skipped\nexit=%s\n' "${PROBE_STATUS}" >>"${OUT_DIR}/metadata.txt"
  exit "${PROBE_STATUS}"
fi

# Validate every expected sample before publishing a summary. Keep raw output and the direct
# probe exit even when the probe exits zero with malformed or incomplete evidence.
VALIDATION_STATUS=0
VALIDATION_RESULT=passed
if python3 "${SCRIPT_DIR}/perf_samples.py" --row "${ROW}" --revision "${REVISION}" \
  --dirty "${DIRTY}" "${OUT_DIR}/samples.jsonl" \
  >"${OUT_DIR}/summary.pending.json" 2>"${OUT_DIR}/validation.log"; then
  mv -- "${OUT_DIR}/summary.pending.json" "${OUT_DIR}/summary.json"
else
  VALIDATION_STATUS=$?
  if ((VALIDATION_STATUS == 3)); then
    VALIDATION_RESULT=unavailable
  else
    VALIDATION_RESULT=failed
  fi
  rm -f -- "${OUT_DIR}/summary.pending.json"
fi
printf 'validation=%s\nvalidation_exit=%s\nexit=%s\n' "${VALIDATION_RESULT}" "${VALIDATION_STATUS}" "${VALIDATION_STATUS}" \
  >>"${OUT_DIR}/metadata.txt"
exit "${VALIDATION_STATUS}"
