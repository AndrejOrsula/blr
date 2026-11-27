#!/usr/bin/env bash
# Deterministic host fixture for package-gate executable and discovery guards.
#
# The fixture supplies fake cargo, find, and tar commands so both fail-open
# paths are exercised without building either crate.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=scripts/package_stage.lib.sh
source "${REPO_ROOT}/scripts/package_stage.lib.sh"
ORIGINAL_PATH="${PATH}"
# The same interpreter choice as scripts/package_gate.sh.
LOCK_PYTHON="${PYO3_PYTHON:-python3}"
if ! "${LOCK_PYTHON}" -c \
  'import sys, tomllib; sys.exit(0 if sys.version_info >= (3, 11) else 1)' >/dev/null 2>&1; then
  echo 'package gate fixture requires PYO3_PYTHON (or python3) with Python 3.11+ and tomllib' >&2
  exit 1
fi
read_manifest_excludes() {
  "${LOCK_PYTHON}" - "$1" <<'PY'
import sys
import tomllib

with open(sys.argv[1], "rb") as manifest_file:
    package = tomllib.load(manifest_file).get("package", {})
for path in package.get("exclude", []):
    print(path)
PY
}
FIXTURE_ROOT="$(mktemp -d -t blr-package-gate-fixture.XXXXXX)"
trap 'rm -rf -- "${FIXTURE_ROOT}"' EXIT

FAKE_BIN="${FIXTURE_ROOT}/bin"
mkdir -p "${FAKE_BIN}"

cat >"${FAKE_BIN}/cargo" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
if [[ -n "${FAKE_EXPECT_TOOLCHAIN:-}" && "${RUSTUP_TOOLCHAIN:-}" != "${FAKE_EXPECT_TOOLCHAIN}" ]]; then
  echo "Cargo saw toolchain '${RUSTUP_TOOLCHAIN:-}', expected '${FAKE_EXPECT_TOOLCHAIN}'" >&2
  exit 95
fi
[[ -z "${FAKE_EXPECT_TOOLCHAIN:-}" ]] || printf 'T:%s\n' "${RUSTUP_TOOLCHAIN}" >>"${FAKE_CARGO_LOG}"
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

if [[ " $* " == *'consumer app/Cargo.toml'* ]]; then
  printf '%s\n' "$*" >>"${FAKE_CONSUMER_LOG}"
  if [[ "${FAKE_CONSUMER_FAIL_FEATURES:-}" != '' \
    && " $* " == *" ${FAKE_CONSUMER_FAIL_FEATURES} "* ]]; then
    echo 'injected standalone consumer failure' >&2
    exit 23
  fi
  if [[ "${FAKE_CONSUMER_FAIL_TEST_FEATURES:-}" != '' \
    && " $* " == *' test '* \
    && " $* " == *" ${FAKE_CONSUMER_FAIL_TEST_FEATURES} "* ]]; then
    echo 'injected standalone consumer test failure' >&2
    exit 24
  fi
  if [[ " $* " == *' run '* && "${FAKE_CONSUMER_NO_MARKER:-0}" != 1 ]]; then
    printf 'BLR_DOWNSTREAM_CONSUMER_PASS\n'
  fi
  if [[ " $* " == *' test '* && "${FAKE_CONSUMER_NO_TEST_RESULT:-0}" != 1 ]]; then
    printf 'test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n'
  fi
fi

if [[ " $* " == *' metadata '* ]]; then
  printf '{"packages":[{"name":"blr","version":"0.2.0","source":null},{"name":"blr_sys","version":"0.1.0","source":null},{"name":"pinned","version":"1.0.0","source":"registry+https://github.com/rust-lang/crates.io-index"}]}\n'
  echo 'benign Cargo metadata diagnostic' >&2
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
  if [[ -n "${FAKE_PACKAGE_TARGET_LOG:-}" ]]; then
    printf '%s\n' "$(cd -- "${target_dir}" && pwd)" >>"${FAKE_PACKAGE_TARGET_LOG}"
  fi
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

cat >"${FAKE_BIN}/rustup" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
[[ "${1:-}" == show && "${2:-}" == active-toolchain ]]
if [[ "$PWD" == "${FAKE_RUSTUP_CHECKOUT}" ]]; then
  printf 'fixture-root-pinned (overridden by rust-toolchain.toml)\n'
else
  printf 'fixture-directory-default (default)\n'
fi
EOF
chmod 0755 "${FAKE_BIN}/rustup"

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

cat >"${FAKE_BIN}/tar" <<'FAKE_TAR_EOF'
#!/usr/bin/env bash
set -euo pipefail

printf 'x' >>"${FAKE_TAR_LOG}"
if [[ "${1:-}" == -tzf ]]; then
  listing="${FAKE_TAR_LIST:-}"
  [[ "${2:-}" != *blr_sys* ]] || listing="${FAKE_TAR_LIST_SYS:-${listing}}"
  [[ "${2:-}" == *blr_sys* ]] || listing="${FAKE_TAR_LIST_BLR:-${listing}}"
  if [[ -n "${listing}" ]]; then
    printf '%s\n' "${listing}"
    exit 0
  fi
fi
if [[ "${1:-}" == -xzf ]]; then
  archive="${2}"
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
  root="${extraction_dir}/blr_sys-fixture root
line"
  mkdir -p "${root}"
  if [[ "${archive}" == *blr_sys* ]]; then
    crate=blr_sys
    version=0.1.0
  else
    crate=blr
    version=0.2.0
  fi
  cat >"${root}/Cargo.toml" <<EOF
[package]
name = "${crate}"
version = "${version}"
edition = "2024"
EOF
  cat >"${root}/Cargo.lock" <<EOF
version = 4

[[package]]
name = "${crate}"
version = "${version}"

[[package]]
name = "pinned"
version = "1.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
EOF
fi
exit "${FAKE_TAR_STATUS}"
FAKE_TAR_EOF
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
if [[ -n "${BLR_STAGE_TARGET_RECORD:-}" ]]; then
  printf '%s\t%s\n' "$PWD" "$(cd -- "${target_dir}" && pwd)" >>"${BLR_STAGE_TARGET_RECORD}"
fi
if [[ -n "${BLR_STAGE_CARGO_RECORD:-}" ]]; then
  printf '%s\n' "$*" >>"${BLR_STAGE_CARGO_RECORD}"
fi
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

# Exercise the shared seam with a real checkout path containing spaces, a quote and a backslash.
# The captured Cargo argument must carry the absolute path as one TOML basic string.
quoted_repo="${FIXTURE_ROOT}/checkout space \" quoted \\ segment"
quoted_target="${FIXTURE_ROOT}/quoted-target"
quoted_work="${FIXTURE_ROOT}/quoted-work"
mkdir -p "${quoted_repo}/crates" "${quoted_target}" "${quoted_work}"
cp -- "${REPO_ROOT}/Cargo.toml" "${REPO_ROOT}/Cargo.lock" \
  "${REPO_ROOT}/README.md" "${REPO_ROOT}/LICENSE-MIT" "${REPO_ROOT}/LICENSE-APACHE" \
  "${quoted_repo}/"
cp -a -- "${REPO_ROOT}/crates/blr" "${quoted_repo}/crates/blr"
quoted_record="${FIXTURE_ROOT}/quoted-cargo-record"
PATH="${DETERMINISTIC_BIN}:${ORIGINAL_PATH}" BLR_STAGE_CARGO_RECORD="${quoted_record}" bash -c '
    set -euo pipefail
    source "$1/scripts/package_stage.lib.sh"
    blr_package_stage_create "$2" "$3" "$4" "$5" 1
    blr_package_stage_cleanup
  ' _ "${REPO_ROOT}" "${quoted_repo}" "${quoted_target}" "${quoted_work}" "${DETERMINISTIC_BIN}/cargo"
quoted_path="${quoted_repo}/crates/blr_sys"
quoted_escaped="${quoted_path//\\/\\\\}"
quoted_escaped="${quoted_escaped//\"/\\\"}"
grep -Fq -- "patch.crates-io.blr_sys.path=\"${quoted_escaped}\"" "${quoted_record}" || {
  echo 'staged package patch failed to TOML-quote the path containing a quote and backslash' >&2
  cat "${quoted_record}" >&2
  exit 1
}
echo 'path quoting: PASS — staged Cargo argument preserves real space, quote and backslash path'

run_gate() {
  local label="$1" expected_status="$2" target_dir="$3"
  local cargo_log="${FIXTURE_ROOT}/${label}.cargo"
  local find_count="${FIXTURE_ROOT}/${label}.find"
  local tar_log="${FIXTURE_ROOT}/${label}.tar"
  local consumer_log="${FIXTURE_ROOT}/${label}.consumer"
  local output_file="${FIXTURE_ROOT}/${label}.output"
  local status

  if (
    CARGO="${CARGO_OVERRIDE:-}" \
    FAKE_ARCHIVE_PATH="${FAKE_ARCHIVE_PATH}" \
    FAKE_ARCHIVE_DYNAMIC="${FAKE_ARCHIVE_DYNAMIC:-0}" \
    FAKE_CARGO_LOG="${cargo_log}" \
    FAKE_EXPECT_TOOLCHAIN="${FAKE_EXPECT_TOOLCHAIN:-}" \
    FAKE_RUSTUP_CHECKOUT="${REPO_ROOT}" \
    FAKE_PACKAGE_TARGET_LOG="${FAKE_PACKAGE_TARGET_LOG:-}" \
    FAKE_CONSUMER_LOG="${consumer_log}" \
    FAKE_CONSUMER_FAIL_FEATURES="${FAKE_CONSUMER_FAIL_FEATURES:-}" \
    FAKE_CONSUMER_FAIL_TEST_FEATURES="${FAKE_CONSUMER_FAIL_TEST_FEATURES:-}" \
    FAKE_CONSUMER_NO_MARKER="${FAKE_CONSUMER_NO_MARKER:-0}" \
    FAKE_CONSUMER_NO_TEST_RESULT="${FAKE_CONSUMER_NO_TEST_RESULT:-0}" \
    FAKE_FORBIDDEN_LOG="${FIXTURE_ROOT}/forbidden-cargo" \
    FAKE_FIND_COUNT="${find_count}" \
    FAKE_FIND_FAILURE_CALL="${FAKE_FIND_FAILURE_CALL}" \
    FAKE_FIND_OUTPUT_PATH="${FAKE_FIND_OUTPUT_PATH}" \
    FAKE_FIND_STATUS="${FAKE_FIND_STATUS}" \
    FAKE_NON_PACKAGE_STATUS=0 \
    FAKE_TAR_LOG="${tar_log}" \
    FAKE_TAR_LIST="${FAKE_TAR_LIST:-}" \
    FAKE_TAR_LIST_SYS="${FAKE_TAR_LIST_SYS:-}" \
    FAKE_TAR_LIST_BLR="${FAKE_TAR_LIST_BLR:-}" \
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

# Exercise the public gate entry point with a checkout-relative --target-dir. Its two package
# commands must resolve the same directory even though the staged command changes working root.
gate_relative_target="${FIXTURE_ROOT}/relative-gate-target"
gate_relative_arg="$(realpath --relative-to="${REPO_ROOT}" "${gate_relative_target}")"
mkdir -p "${gate_relative_target}"
FAKE_ARCHIVE_PATH="${gate_relative_target}/package/fixture.crate"
FAKE_ARCHIVE_DYNAMIC=1
FAKE_FIND_FAILURE_CALL=99
FAKE_FIND_OUTPUT_PATH=''
FAKE_FIND_STATUS=0
FAKE_TAR_STATUS=0
FAKE_TAR_LIST_SYS=''
FAKE_TAR_LIST_BLR=''
gate_target_record="${FIXTURE_ROOT}/relative-gate-target-record"
FAKE_PACKAGE_TARGET_LOG="${gate_target_record}"
if [[ -v RUSTUP_TOOLCHAIN ]]; then
  had_rustup_toolchain=1
  saved_rustup_toolchain="${RUSTUP_TOOLCHAIN}"
else
  had_rustup_toolchain=0
fi
unset RUSTUP_TOOLCHAIN
FAKE_EXPECT_TOOLCHAIN='fixture-root-pinned'
run_gate relative-gate-target 0 "${gate_relative_arg}"
grep -Fq 'fixture-root-pinned' "${FIXTURE_ROOT}/relative-gate-target.cargo" || {
  echo 'Cargo fixture did not record checkout-selected toolchain evidence' >&2
  exit 1
}
unset FAKE_EXPECT_TOOLCHAIN
unset FAKE_PACKAGE_TARGET_LOG
if ((had_rustup_toolchain)); then
  export RUSTUP_TOOLCHAIN="${saved_rustup_toolchain}"
else
  unset RUSTUP_TOOLCHAIN
fi
mapfile -t gate_target_rows <"${gate_target_record}"
[[ "${#gate_target_rows[@]}" -eq 2 && "${gate_target_rows[0]}" == "${gate_target_rows[1]}" ]] || {
  echo 'package gate relative --target-dir did not resolve consistently' >&2
  cat "${gate_target_record}" >&2
  exit 1
}
echo 'package gate relative target: PASS — both archive builds used the same absolute directory'
echo 'package gate toolchain: PASS — rustup selection from checkout carried across staged roots'

override_target="${FIXTURE_ROOT}/explicit-toolchain-target"
mkdir -p "${override_target}"
FAKE_ARCHIVE_PATH="${override_target}/package/fixture.crate"
RUSTUP_TOOLCHAIN='fixture-explicit-override'
export RUSTUP_TOOLCHAIN
FAKE_EXPECT_TOOLCHAIN="${RUSTUP_TOOLCHAIN}"
run_gate explicit-toolchain-override 0 "${override_target}"
unset FAKE_EXPECT_TOOLCHAIN RUSTUP_TOOLCHAIN
echo 'explicit Rustup override: PASS — caller-selected toolchain preserved'

# Every manifest exclusion is independently injected into its matching fake archive. This keeps
# the fixture aligned with Cargo's source of truth without copying path names into gate scripts.
for crate in blr_sys blr; do
  manifest="${REPO_ROOT}/crates/${crate}/Cargo.toml"
  if manifest_excludes="$(read_manifest_excludes "${manifest}")"; then
    :
  else
    echo "could not read exclusions from ${manifest}" >&2
    exit 1
  fi
  mapfile -t excluded_paths <<<"${manifest_excludes}"
  for excluded_path in "${excluded_paths[@]}"; do
    exclusion_target="${FIXTURE_ROOT}/exclusion target"
    /bin/rm -rf -- "${exclusion_target}"
    mkdir -p "${exclusion_target}"
    FAKE_ARCHIVE_PATH="${exclusion_target}/package/fixture.crate"
    FAKE_ARCHIVE_DYNAMIC=1
    FAKE_FIND_FAILURE_CALL=99
    FAKE_FIND_OUTPUT_PATH=''
    FAKE_FIND_STATUS=0
    FAKE_TAR_STATUS=0
    FAKE_TAR_LIST_SYS=''
    FAKE_TAR_LIST_BLR=''
    archive_entry="${excluded_path}"
    [[ "${excluded_path}" != */ ]] || archive_entry+="fixture.file"
    if [[ "${crate}" == blr_sys ]]; then
      FAKE_TAR_LIST_SYS="blr_sys-fixture/${archive_entry}"
    else
      FAKE_TAR_LIST_BLR="blr-fixture/${archive_entry}"
    fi
    exclusion_label="exclude-${crate}-${excluded_path//\//-}"
    run_gate "${exclusion_label}" 1 "${exclusion_target}"
    grep -Fq "contains repository-only path ${excluded_path}" \
      "${FIXTURE_ROOT}/${exclusion_label}.output" || {
      echo "archive exclusion fixture did not reject ${crate}/${excluded_path}" >&2
      cat "${FIXTURE_ROOT}/${exclusion_label}.output" >&2
      exit 1
    }
  done
done
FAKE_TAR_LIST=''
FAKE_TAR_LIST_SYS=''
FAKE_TAR_LIST_BLR=''
echo 'archive exclusions: PASS — every exclusion from both package manifests rejected'

boundary_target="${FIXTURE_ROOT}/archive-boundary-target"
mkdir -p "${boundary_target}"
FAKE_ARCHIVE_PATH="${boundary_target}/package/fixture.crate"
sys_excludes="$(read_manifest_excludes "${REPO_ROOT}/crates/blr_sys/Cargo.toml")"
blr_excludes="$(read_manifest_excludes "${REPO_ROOT}/crates/blr/Cargo.toml")"
sys_boundary_path="${sys_excludes%%$'\n'*}"
blr_boundary_path="${blr_excludes%%$'\n'*}"
[[ "${blr_boundary_path}" != */ ]] || blr_boundary_path="${blr_boundary_path%/}"
FAKE_TAR_LIST_SYS="wrong-blr_sys-fixture/${sys_boundary_path}"
FAKE_TAR_LIST_BLR="blr-fixture/${blr_boundary_path}.backup"
FAKE_TAR_LIST_BLR+=$'\n'"other/blr-fixture/${blr_boundary_path}"
run_gate archive-exclusion-boundaries 0 "${boundary_target}"
FAKE_TAR_LIST_SYS=''
FAKE_TAR_LIST_BLR=''
echo 'archive exclusion boundaries: PASS — mismatched roots and file-prefix variants accepted'

consumer_target="${FIXTURE_ROOT}/standalone consumer target"
mkdir -p "${consumer_target}"
FAKE_ARCHIVE_PATH="${consumer_target}/package/fixture.crate"
FAKE_ARCHIVE_DYNAMIC=1
FAKE_FIND_FAILURE_CALL=99
FAKE_FIND_OUTPUT_PATH=''
FAKE_FIND_STATUS=0
FAKE_TAR_STATUS=0
FAKE_RM_FAIL_SUFFIX=''
run_gate standalone-consumer 0 "${consumer_target}"
consumer_log="${FIXTURE_ROOT}/standalone-consumer.consumer"
[[ -f "${consumer_log}" ]] || {
  echo 'standalone consumer never invoked Cargo' >&2
  cat "${FIXTURE_ROOT}/standalone-consumer.output" >&2
  exit 1
}
for features in --no-default-features --all-features; do
  [[ "$(<"${consumer_log}")" == *"run --locked ${features}"* ]] || {
    echo "standalone consumer omitted locked ${features} run" >&2
    cat "${consumer_log}" >&2
    exit 1
  }
  [[ "$(<"${consumer_log}")" == *"test --locked ${features}"* ]] || {
    echo "standalone consumer omitted locked ${features} tests" >&2
    cat "${consumer_log}" >&2
    exit 1
  }
done
grep -Fc 'BLR_DOWNSTREAM_CONSUMER_PASS' \
  "${FIXTURE_ROOT}/standalone-consumer.output" | grep -Fxq '2' || {
  echo 'standalone consumer did not emit its completion marker for both feature runs' >&2
  cat "${FIXTURE_ROOT}/standalone-consumer.output" >&2
  exit 1
}
grep -Fq 'package gate: PASS' "${FIXTURE_ROOT}/standalone-consumer.output" || {
  echo 'successful standalone consumer did not produce the package PASS marker' >&2
  cat "${FIXTURE_ROOT}/standalone-consumer.output" >&2
  exit 1
}
echo 'standalone consumer: PASS — both locked feature builds reached fake Cargo'
grep -Fq 'benign Cargo metadata diagnostic' "${FIXTURE_ROOT}/standalone-consumer.output" || {
  echo 'metadata diagnostic was not displayed separately from valid JSON stdout' >&2
  cat "${FIXTURE_ROOT}/standalone-consumer.output" >&2
  exit 1
}

failed_consumer_target="${FIXTURE_ROOT}/failed consumer target"
mkdir -p "${failed_consumer_target}"
FAKE_CONSUMER_FAIL_FEATURES=--all-features
run_gate consumer-failed-build 23 "${failed_consumer_target}"
unset FAKE_CONSUMER_FAIL_FEATURES
grep -Fq 'injected standalone consumer failure' "${FIXTURE_ROOT}/consumer-failed-build.output" || {
  echo 'consumer failure fixture did not reach its injected Cargo failure' >&2
  cat "${FIXTURE_ROOT}/consumer-failed-build.output" >&2
  exit 1
}
if grep -Fq 'package gate: PASS' "${FIXTURE_ROOT}/consumer-failed-build.output"; then
  echo 'failed standalone consumer was followed by the package PASS marker' >&2
  exit 1
fi
echo 'consumer failure propagation: PASS — failed build rejected the package gate without PASS'

failed_test_target="${FIXTURE_ROOT}/failed consumer test target"
mkdir -p "${failed_test_target}"
FAKE_CONSUMER_FAIL_TEST_FEATURES=--all-features
run_gate consumer-failed-test 24 "${failed_test_target}"
unset FAKE_CONSUMER_FAIL_TEST_FEATURES
grep -Fq 'injected standalone consumer test failure' \
  "${FIXTURE_ROOT}/consumer-failed-test.output" || {
  echo 'consumer test failure fixture did not reach its injected Cargo failure' >&2
  cat "${FIXTURE_ROOT}/consumer-failed-test.output" >&2
  exit 1
}
if grep -Fq 'package gate: PASS' "${FIXTURE_ROOT}/consumer-failed-test.output"; then
  echo 'failed standalone consumer tests were followed by the package PASS marker' >&2
  exit 1
fi
echo 'consumer test failure propagation: PASS — test exit 24 rejected the package gate'

marker_target="${FIXTURE_ROOT}/consumer no marker target"
mkdir -p "${marker_target}"
FAKE_CONSUMER_NO_MARKER=1
run_gate consumer-no-marker 1 "${marker_target}"
unset FAKE_CONSUMER_NO_MARKER
grep -Fq 'without BLR_DOWNSTREAM_CONSUMER_PASS' "${FIXTURE_ROOT}/consumer-no-marker.output" || {
  echo 'consumer exit-0 without its completion marker was not rejected' >&2
  cat "${FIXTURE_ROOT}/consumer-no-marker.output" >&2
  exit 1
}
if grep -Fq 'package gate: PASS' "${FIXTURE_ROOT}/consumer-no-marker.output"; then
  echo 'consumer without a completion marker was followed by the package PASS marker' >&2
  exit 1
fi
echo 'consumer completion marker: PASS — successful no-op command rejected without marker'

test_result_target="${FIXTURE_ROOT}/consumer no test result target"
mkdir -p "${test_result_target}"
FAKE_CONSUMER_NO_TEST_RESULT=1
run_gate consumer-no-test-result 1 "${test_result_target}"
unset FAKE_CONSUMER_NO_TEST_RESULT
grep -Fq 'without a passing test result' "${FIXTURE_ROOT}/consumer-no-test-result.output" || {
  echo 'consumer test exit-0 without test completion evidence was not rejected' >&2
  cat "${FIXTURE_ROOT}/consumer-no-test-result.output" >&2
  exit 1
}
echo 'consumer test completion: PASS — successful no-op test command rejected'

# Existing registry and git pins must survive offline lock expansion. Exercise missing, altered,
# and malformed lockfiles as independent fail-closed fixtures.
seed_lock="${FIXTURE_ROOT}/consumer-lock-seed.lock"
cat >"${seed_lock}" <<'EOF'
version = 4

[[package]]
name = "pinned"
version = "1.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
EOF
missing_lock="${FIXTURE_ROOT}/consumer-lock-missing-pin.lock"
cat >"${missing_lock}" <<'EOF'
version = 4

[[package]]
name = "unseeded"
version = "1.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
EOF
empty_metadata="${FIXTURE_ROOT}/consumer-lock-empty-metadata.json"
printf '{"packages":[]}\n' >"${empty_metadata}"
metadata="${FIXTURE_ROOT}/consumer-lock-metadata.json"
printf '{"packages":[{"name":"blr","version":"0.2.0","source":null},{"name":"blr_sys","version":"0.1.0","source":null},{"name":"pinned","version":"1.0.0","source":"registry+https://github.com/rust-lang/crates.io-index"}]}\n' >"${metadata}"
if "${LOCK_PYTHON}" "${REPO_ROOT}/scripts/package_gate_consumer/check_lock.py" \
  "${seed_lock}" "${missing_lock}" "${metadata}" "${metadata}" \
  >"${FIXTURE_ROOT}/consumer-lock-missing-pin.output" 2>&1; then
  echo 'consumer lock accepted a missing registry pin' >&2
  exit 1
fi
changed_lock="${FIXTURE_ROOT}/consumer-lock-changed-checksum.lock"
sed 's/aaaa/baaa/' "${seed_lock}" >"${changed_lock}"
if "${LOCK_PYTHON}" "${REPO_ROOT}/scripts/package_gate_consumer/check_lock.py" \
  "${seed_lock}" "${changed_lock}" "${metadata}" "${metadata}" \
  >"${FIXTURE_ROOT}/consumer-lock-changed-checksum.output" 2>&1; then
  echo 'consumer lock accepted a changed checksum' >&2
  exit 1
fi
missing_checksum_lock="${FIXTURE_ROOT}/consumer-lock-missing-checksum.lock"
sed '/^checksum = /d' "${seed_lock}" >"${missing_checksum_lock}"
if "${LOCK_PYTHON}" "${REPO_ROOT}/scripts/package_gate_consumer/check_lock.py" \
  "${seed_lock}" "${missing_checksum_lock}" "${metadata}" "${metadata}" \
  >"${FIXTURE_ROOT}/consumer-lock-missing-checksum.output" 2>&1; then
  echo 'consumer lock accepted a missing registry checksum' >&2
  exit 1
fi
invalid_lock="${FIXTURE_ROOT}/consumer-lock-invalid-toml.lock"
printf '[[package]\n' >"${invalid_lock}"
if "${LOCK_PYTHON}" "${REPO_ROOT}/scripts/package_gate_consumer/check_lock.py" \
  "${seed_lock}" "${invalid_lock}" "${metadata}" "${metadata}" \
  >"${FIXTURE_ROOT}/consumer-lock-invalid-toml.output" 2>&1; then
  echo 'consumer lock inspection accepted invalid TOML' >&2
  exit 1
fi
if "${LOCK_PYTHON}" "${REPO_ROOT}/scripts/package_gate_consumer/check_lock.py" \
  "${seed_lock}" "${seed_lock}" "${empty_metadata}" "${metadata}" \
  >"${FIXTURE_ROOT}/consumer-lock-empty-metadata.output" 2>&1; then
  echo 'consumer lock accepted empty metadata package lists' >&2
  exit 1
fi
if "${LOCK_PYTHON}" "${REPO_ROOT}/scripts/package_gate_consumer/check_lock.py" \
  "${seed_lock}" "${seed_lock}" "${metadata}" "${empty_metadata}" \
  >"${FIXTURE_ROOT}/consumer-lock-no-external.output" 2>&1; then
  echo 'consumer lock accepted metadata without external package coverage' >&2
  exit 1
fi
missing_local_metadata="${FIXTURE_ROOT}/consumer-lock-missing-local.json"
printf '{"packages":[{"name":"pinned","version":"1.0.0","source":"registry+https://github.com/rust-lang/crates.io-index"}]}\n' >"${missing_local_metadata}"
if "${LOCK_PYTHON}" "${REPO_ROOT}/scripts/package_gate_consumer/check_lock.py" \
  "${seed_lock}" "${seed_lock}" "${missing_local_metadata}" "${metadata}" \
  >"${FIXTURE_ROOT}/consumer-lock-missing-local.output" 2>&1; then
  echo 'consumer lock accepted metadata missing local blr packages' >&2
  exit 1
fi
echo 'consumer lock pin guards: PASS — empty/malformed metadata, missing local packages, pins, and checksums rejected'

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

echo 'package gate fixture: PASS — executable, discovery, staging, consumer, lock-pin and cleanup cases passed'
