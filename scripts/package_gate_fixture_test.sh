#!/usr/bin/env bash
# Deterministic host fixture for package-gate executable and discovery guards.
#
# The fixture supplies fake cargo, find, and tar commands so both fail-open
# paths are exercised without building either crate.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ORIGINAL_PATH="${PATH}"
FIXTURE_ROOT="$(mktemp -d -t blr-package-gate-fixture.XXXXXX)"
trap 'rm -rf -- "${FIXTURE_ROOT}"' EXIT

FAKE_BIN="${FIXTURE_ROOT}/bin"
mkdir -p "${FAKE_BIN}"

cat >"${FAKE_BIN}/cargo" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
is_package=0
if [[ "${1:-}" == package || ( "${FAKE_ARCHIVE_DYNAMIC:-0}" == 1 && " $* " == *' package '* ) ]]; then
  is_package=1
fi

if [[ "${1:-}" == package ]]; then
  printf 'P' >>"${FAKE_CARGO_LOG}"
elif [[ "${1:-}" == --config ]]; then
  printf 'R' >>"${FAKE_CARGO_LOG}"
else
  printf 'B' >>"${FAKE_CARGO_LOG}"
fi

if ((is_package)); then
  target_dir=''
  for ((index = 1; index <= $#; index++)); do
    argument="${!index}"
    if [[ "${argument}" == --target-dir ]]; then
      next=$((index + 1))
      target_dir="${!next}"
      break
    fi
  done
  [[ -n "${target_dir}" ]]
  mkdir -p "${target_dir}/package"
  if [[ "${FAKE_ARCHIVE_DYNAMIC:-0}" == 1 ]]; then
    crate=blr
    [[ " $* " != *' --package blr_sys '* ]] || crate=blr_sys
    : >"${target_dir}/package/${crate}-fixture.crate"
  else
    : >"${FAKE_ARCHIVE_PATH}"
  fi
fi

if ((!is_package)); then
  exit "${FAKE_NON_PACKAGE_STATUS}"
fi
EOF
chmod 0755 "${FAKE_BIN}/cargo"

cat >"${FAKE_BIN}/forbidden-cargo" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail

printf 'x' >>"${FAKE_FORBIDDEN_LOG}"
exit 0
EOF
chmod 0755 "${FAKE_BIN}/forbidden-cargo"

cat >"${FAKE_BIN}/find" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail

if [[ ! -e "${FAKE_FIND_COUNT}" ]]; then
  printf '1' >"${FAKE_FIND_COUNT}"
  exec /usr/bin/find "$@"
fi

call_count="$(<"${FAKE_FIND_COUNT}")"
call_count=$((call_count + 1))
printf '%s' "${call_count}" >"${FAKE_FIND_COUNT}"
if [[ "${call_count}" -eq "${FAKE_FIND_FAILURE_CALL}" ]]; then
  find_output="${FAKE_FIND_OUTPUT_PATH}"
  if [[ "${find_output}" == __ROOT__ ]]; then
    find_output="${1}/blr_sys-fixture root
line"
  fi
  printf '%s\0' "${find_output}"
  exit "${FAKE_FIND_STATUS}"
fi
exec /usr/bin/find "$@"
EOF
chmod 0755 "${FAKE_BIN}/find"

cat >"${FAKE_BIN}/tar" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail

printf 'x' >>"${FAKE_TAR_LOG}"
if [[ "${1:-}" == -xzf ]]; then
  extraction_dir=''
  for ((index = 1; index < $#; index++)); do
    argument="${!index}"
    if [[ "${argument}" == -C ]]; then
      next=$((index + 1))
      extraction_dir="${!next}"
      break
    fi
  done
  [[ -n "${extraction_dir}" ]]
  mkdir -p "${extraction_dir}/blr_sys-fixture root
line"
fi
exit "${FAKE_TAR_STATUS}"
EOF
chmod 0755 "${FAKE_BIN}/tar"

cat >"${FAKE_BIN}/rm" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
target="${@: -1}"
printf '%s\n' "${target}" >>"${FAKE_RM_LOG}"
if [[ -n "${FAKE_RM_FAIL_SUFFIX:-}" && "${target}" == *"${FAKE_RM_FAIL_SUFFIX}"* ]]; then
  [[ -z "${FAKE_RM_NOOP_SUFFIX:-}" || "${target}" != *"${FAKE_RM_NOOP_SUFFIX}"* ]] || exit 0
  exit 73
fi
exec /bin/rm "$@"
EOF
chmod 0755 "${FAKE_BIN}/rm"

# A small fake Cargo/Git pair exercises the real shared staging seam twice. The
# archive payload is fixed so this fixture proves that separate clean staging
# roots select byte-identical archives without contacting a registry.
DETERMINISTIC_BIN="${FIXTURE_ROOT}/deterministic-bin"
mkdir -p "${DETERMINISTIC_BIN}"
cat >"${DETERMINISTIC_BIN}/cargo" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail

[[ " $* " != *' --no-verify '* ]] || {
  echo 'default package gate unexpectedly disabled Cargo verification' >&2
  exit 96
}

target_dir=''
crate='blr'
for ((index = 1; index <= $#; index++)); do
  argument="${!index}"
  if [[ "${argument}" == --target-dir ]]; then
    next=$((index + 1))
    target_dir="${!next}"
  elif [[ "${argument}" == blr_sys ]]; then
    crate='blr_sys'
  fi
done
[[ -n "${target_dir}" ]]
mkdir -p "${target_dir}/package"
printf 'deterministic-%s-archive-v1\n' "${crate}" \
  >"${target_dir}/package/${crate}-0.1.0.crate"
EOF
chmod 0755 "${DETERMINISTIC_BIN}/cargo"

cat >"${DETERMINISTIC_BIN}/git" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail

if [[ "${1:-}" == -C ]]; then
  shift 2
fi
if [[ "${1:-}" == status ]]; then
  printf ' M crates/blr/Cargo.toml\n'
  exit 0
fi
echo "unexpected fake git invocation: $*" >&2
exit 1
EOF
chmod 0755 "${DETERMINISTIC_BIN}/git"

# A dirty hand-layer source must fail the trusted path before Cargo is invoked.
dirty_target="${FIXTURE_ROOT}/dirty-source-target"
dirty_work="${FIXTURE_ROOT}/dirty-source-work"
mkdir -p "${dirty_target}" "${dirty_work}"
dirty_status=0
if PATH="${DETERMINISTIC_BIN}:${ORIGINAL_PATH}" bash -c '
    set -euo pipefail
    source "$1/scripts/package_stage.lib.sh"
    blr_package_stage_create "$1" "$2" "$3" "$4" 0
  ' _ "${REPO_ROOT}" "${dirty_target}" "${dirty_work}" "${DETERMINISTIC_BIN}/cargo"; then
  dirty_status=0
else
  dirty_status=$?
fi
[[ "${dirty_status}" -eq 1 ]] || {
  echo 'dirty source was accepted on the clean release path' >&2
  exit 1
}
[[ ! -e "${dirty_target}/package" ]] || {
  echo 'dirty source reached Cargo before the clean-path guard' >&2
  exit 1
}
echo 'dirty source guard: PASS — modified blr source rejected without --allow-dirty'

run_deterministic_stage() {
  local label="$1"
  local target_dir="${FIXTURE_ROOT}/${label}-target"
  local work_dir="${FIXTURE_ROOT}/${label}-work"
  mkdir -p "${target_dir}" "${work_dir}"
  PATH="${DETERMINISTIC_BIN}:${ORIGINAL_PATH}" BLR_PACKAGE_STAGE_FIXTURE_LABEL="${label}" bash -c '
      set -euo pipefail
      source "$1/scripts/package_stage.lib.sh"
      blr_package_stage_create "$1" "$2" "$3" "$4" 1
      for archive in "$BLR_PACKAGE_STAGE_SYS_ARCHIVE" "$BLR_PACKAGE_STAGE_BLR_ARCHIVE"; do
        hash_line="$(/usr/bin/sha256sum -- "$archive")"
        printf "%s  %s\\n" "${hash_line%% *}" "${archive##*/}"
      done
      blr_package_stage_cleanup
    ' _ "${REPO_ROOT}" "${target_dir}" "${work_dir}" "${DETERMINISTIC_BIN}/cargo"
}

deterministic_first="$(run_deterministic_stage deterministic-staged-packaging-first)"
[[ ! -e "${FIXTURE_ROOT}/deterministic-staged-packaging-first-work/blr-stage" ]] || {
  echo 'successful staging cleanup left its owned root behind' >&2
  exit 1
}
deterministic_second="$(run_deterministic_stage deterministic-staged-packaging-second)"
[[ ! -e "${FIXTURE_ROOT}/deterministic-staged-packaging-second-work/blr-stage" ]] || {
  echo 'successful staging cleanup left its owned root behind' >&2
  exit 1
}
if [[ "${deterministic_first}" != "${deterministic_second}" ]]; then
  echo 'deterministic staged packaging: archive hashes differ' >&2
  diff -u <(printf '%s\n' "${deterministic_first}") \
    <(printf '%s\n' "${deterministic_second}") >&2 || true
  exit 1
fi
echo 'deterministic staged packaging: PASS — two clean staging runs selected identical archive hashes'

run_gate() {
  local label="$1" expected_status="$2" target_dir="$3"
  local cargo_log="${FIXTURE_ROOT}/${label}.cargo"
  local find_count="${FIXTURE_ROOT}/${label}.find"
  local tar_log="${FIXTURE_ROOT}/${label}.tar"
  local output_file="${FIXTURE_ROOT}/${label}.output"
  local status

  if (
    CARGO="${CARGO_OVERRIDE:-}" \
    FAKE_ARCHIVE_PATH="${FAKE_ARCHIVE_PATH}" \
    FAKE_ARCHIVE_DYNAMIC="${FAKE_ARCHIVE_DYNAMIC:-0}" \
    FAKE_CARGO_LOG="${cargo_log}" \
    FAKE_FORBIDDEN_LOG="${FIXTURE_ROOT}/forbidden-cargo" \
    FAKE_FIND_COUNT="${find_count}" \
    FAKE_FIND_FAILURE_CALL="${FAKE_FIND_FAILURE_CALL}" \
    FAKE_FIND_OUTPUT_PATH="${FAKE_FIND_OUTPUT_PATH}" \
    FAKE_FIND_STATUS="${FAKE_FIND_STATUS}" \
    FAKE_NON_PACKAGE_STATUS=0 \
    FAKE_TAR_LOG="${tar_log}" \
    FAKE_TAR_STATUS="${FAKE_TAR_STATUS}" \
    FAKE_RM_LOG="${FIXTURE_ROOT}/${label}.rm" \
    FAKE_RM_FAIL_SUFFIX="${FAKE_RM_FAIL_SUFFIX:-}" \
    FAKE_RM_NOOP_SUFFIX="${FAKE_RM_NOOP_SUFFIX:-}" \
    PATH="${FAKE_BIN}:${ORIGINAL_PATH}" \
      bash "${REPO_ROOT}/scripts/package_gate.sh" \
        --allow-dirty --target-dir "${target_dir}"
  ) >"${output_file}" 2>&1; then
    status=0
  else
    status=$?
  fi

  if [[ "${status}" -ne "${expected_status}" ]]; then
    echo "${label}: expected package gate exit ${expected_status}, got ${status}" >&2
    cat "${output_file}" >&2
    return 1
  fi
}

# An ambient CARGO executable override must be rejected before any package
# command, even when a safe cargo is available on PATH.
override_target="${FIXTURE_ROOT}/override target"
mkdir -p "${override_target}"
FAKE_ARCHIVE_PATH="${FIXTURE_ROOT}/override.crate"
FAKE_FIND_FAILURE_CALL=2
FAKE_FIND_OUTPUT_PATH="${FAKE_ARCHIVE_PATH}"
FAKE_FIND_STATUS=37
FAKE_TAR_STATUS=79
CARGO_OVERRIDE="${FAKE_BIN}/forbidden-cargo"
run_gate fake-cargo-override 1 "${override_target}"
[[ ! -e "${FIXTURE_ROOT}/forbidden-cargo" ]] || {
  echo 'arbitrary CARGO override was executed' >&2
  exit 1
}
[[ ! -e "${FIXTURE_ROOT}/fake-cargo-override.cargo" ]] || {
  echo 'CARGO override rejection progressed to PATH cargo' >&2
  exit 1
}
unset CARGO_OVERRIDE

# A final symlink to a directory must be rejected before mkdir/find and before
# any package command. Include whitespace and a newline in the link path.
symlink_real="${FIXTURE_ROOT}/real target"
symlink_path="${FIXTURE_ROOT}/target link
line"
mkdir -p "${symlink_real}"
ln -s -- "${symlink_real}" "${symlink_path}"
FAKE_ARCHIVE_PATH="${FIXTURE_ROOT}/unused.crate"
FAKE_FIND_FAILURE_CALL=2
FAKE_FIND_OUTPUT_PATH="${FAKE_ARCHIVE_PATH}"
FAKE_FIND_STATUS=37
FAKE_TAR_STATUS=79
run_gate final-symlink 1 "${symlink_path}"
[[ ! -e "${FIXTURE_ROOT}/final-symlink.cargo" ]] || {
  echo 'final symlink was accepted far enough to invoke cargo' >&2
  exit 1
}
[[ ! -e "${FIXTURE_ROOT}/final-symlink.find" ]] || {
  echo 'final symlink was accepted far enough to invoke find' >&2
  exit 1
}

# A find implementation may emit a valid path and then fail. The package gate
# must retain that status, while the NUL-delimited path remains one item even
# with spaces and an embedded newline.
normal_target="${FIXTURE_ROOT}/package target"
archive_path="${normal_target}/package/blr_sys-fixture archive
name.crate"
mkdir -p "${normal_target}"
FAKE_ARCHIVE_PATH="${archive_path}"
FAKE_FIND_FAILURE_CALL=2
FAKE_FIND_OUTPUT_PATH="${archive_path}"
FAKE_FIND_STATUS=37
FAKE_TAR_STATUS=79
run_gate emitted-output-error 37 "${normal_target}"
[[ "$(<"${FIXTURE_ROOT}/emitted-output-error.cargo")" == P ]] || {
  echo 'archive find failure was ignored and later package work progressed' >&2
  exit 1
}
if [[ -e "${FIXTURE_ROOT}/emitted-output-error.tar" ]]; then
  echo 'find failure was ignored and archive processing progressed' >&2
  exit 1
fi

# Root discovery has the same failure mode after extraction. Let the fake tar
# create one newline-bearing root, then fail the third find call after emitting
# that root. No extracted-crate build may start afterward.
root_target="${FIXTURE_ROOT}/root package target"
root_archive="${root_target}/package/blr_sys-root archive.crate"
mkdir -p "${root_target}"
FAKE_ARCHIVE_PATH="${root_archive}"
FAKE_FIND_FAILURE_CALL=3
FAKE_FIND_OUTPUT_PATH=__ROOT__
FAKE_FIND_STATUS=41
FAKE_TAR_STATUS=0
run_gate emitted-root-error 41 "${root_target}"
[[ "$(<"${FIXTURE_ROOT}/emitted-root-error.cargo")" == PR ]] || {
  echo 'root find failure was ignored and extracted-crate build progressed' >&2
  cat "${FIXTURE_ROOT}/emitted-root-error.cargo" >&2
  cat "${FIXTURE_ROOT}/emitted-root-error.output" >&2
  exit 1
}
grep -Fq 'cleanup also failed after package-stage error (status 73)' \
  "${FIXTURE_ROOT}/emitted-root-error.output" && {
  echo 'unexpected cleanup injection in primary-failure case' >&2
  exit 1
}

# A primary failure retains its status when staging cleanup also fails; the secondary failure
# remains explicit, and removing the owned work directory still removes the staged tree.
FAKE_FIND_FAILURE_CALL=3
FAKE_FIND_OUTPUT_PATH=__ROOT__
FAKE_FIND_STATUS=41
FAKE_TAR_STATUS=0
primary_cleanup_target="${FIXTURE_ROOT}/primary cleanup target"
mkdir -p "${primary_cleanup_target}"
FAKE_ARCHIVE_PATH="${primary_cleanup_target}/package/blr_sys-primary.crate"
FAKE_RM_FAIL_SUFFIX='/blr-stage'
run_gate cleanup-after-primary-error 41 "${primary_cleanup_target}"
FAKE_RM_FAIL_SUFFIX=''
grep -Fq 'cleanup also failed after package-stage error (status 73)' \
  "${FIXTURE_ROOT}/cleanup-after-primary-error.output" || {
  echo 'package gate lost secondary cleanup failure diagnostic' >&2
  cat "${FIXTURE_ROOT}/cleanup-after-primary-error.output" >&2
  exit 1
}

# A successful gate must become a failure when cleanup cannot remove its staging root.
normal_cleanup_target="${FIXTURE_ROOT}/normal cleanup target"
mkdir -p "${normal_cleanup_target}"
FAKE_ARCHIVE_PATH="${normal_cleanup_target}/package/blr_sys-cleanup.crate"
FAKE_FIND_FAILURE_CALL=99
FAKE_FIND_OUTPUT_PATH=''
FAKE_FIND_STATUS=0
FAKE_TAR_STATUS=0
FAKE_ARCHIVE_DYNAMIC=1
FAKE_RM_FAIL_SUFFIX='/blr-stage'
cleanup_failure_target="${FIXTURE_ROOT}/cleanup failure target"
mkdir -p "${cleanup_failure_target}"
run_gate cleanup-failure 73 "${cleanup_failure_target}"
FAKE_RM_FAIL_SUFFIX=''
grep -Fq 'package-stage cleanup failed (status 73)' "${FIXTURE_ROOT}/cleanup-failure.output" || {
  echo 'package gate suppressed successful-run cleanup failure' >&2
  exit 1
}

# An owned gate work-directory deletion failure reports the residue and changes success to a
# failure. Assert the directory remains after the injected failure, then remove it explicitly.
FAKE_RM_FAIL_SUFFIX='blr-package-gate.'
work_cleanup_target="${FIXTURE_ROOT}/work cleanup target"
mkdir -p "${work_cleanup_target}"
run_gate work-directory-cleanup-failure 73 "${work_cleanup_target}"
FAKE_RM_FAIL_SUFFIX=''
FAKE_ARCHIVE_DYNAMIC=0
cleanup_path="$(tail -n 1 "${FIXTURE_ROOT}/work-directory-cleanup-failure.rm")"
[[ -d "${cleanup_path}" ]] || {
  echo 'package gate did not retain the injected work-directory cleanup failure' >&2
  exit 1
}
grep -Fq 'failed to remove work directory' \
  "${FIXTURE_ROOT}/work-directory-cleanup-failure.output" || {
  echo 'package gate suppressed owned work-directory cleanup failure' >&2
  exit 1
}
/bin/rm -rf -- "${cleanup_path}"

# A remover that reports success but leaves the staging root must still make the gate fail.
FAKE_RM_FAIL_SUFFIX='/blr-stage'
FAKE_RM_NOOP_SUFFIX='/blr-stage'
remains_target="${FIXTURE_ROOT}/remains cleanup target"
mkdir -p "${remains_target}"
run_gate cleanup-remains 1 "${remains_target}"
FAKE_RM_FAIL_SUFFIX=''
FAKE_RM_NOOP_SUFFIX=''
grep -Fq 'staging root remains after cleanup' "${FIXTURE_ROOT}/cleanup-remains.output" || {
  echo 'package gate accepted a staging root left behind by a successful rm' >&2
  exit 1
}
