#!/usr/bin/env bash
# Adversarial fixtures for the release artifact contract.
set -euo pipefail
unset BASH_ENV ENV CDPATH

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ARTIFACT_SCRIPT="${SCRIPT_DIR}/release_artifact.sh"
SOURCE_SHA='0123456789abcdef0123456789abcdef01234567'
TAG='v0.2.0'
TEMP_DIR="$(mktemp -d -t blr-release-artifact-fixture.XXXXXX)"
trap 'rm -rf -- "${TEMP_DIR}"' EXIT
FAKE_BIN="${TEMP_DIR}/bin"
mkdir -p "${FAKE_BIN}"
cat >"${FAKE_BIN}/rm" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
target="${@: -1}"
case "${target}" in
  *blr-release-artifact.*|*blr-release-artifact-create.*)
    printf '%s\n' "${target}" >>"${FAKE_RM_LOG}"
    case "${FAKE_RM_MODE}" in
      noop) exit 0 ;;
      fail) exit 73 ;;
    esac
    ;;
esac
exec /bin/rm "$@"
EOF
chmod +x "${FAKE_BIN}/rm"

expect_failure() {
  local label="$1"
  shift
  if "$@"; then
    echo "${label}: expected failure" >&2
    exit 1
  fi
}

PACKAGE_DIR="${TEMP_DIR}/package"
ARTIFACT_DIR="${TEMP_DIR}/artifact"
mkdir -p "${PACKAGE_DIR}/blr_sys-0.1.0" "${PACKAGE_DIR}/blr-0.2.0"
printf '%s\n' 'blr_sys archive fixture' >"${PACKAGE_DIR}/blr_sys-0.1.0/Cargo.toml"
printf '%s\n' 'blr archive fixture' >"${PACKAGE_DIR}/blr-0.2.0/Cargo.toml"
tar -czf "${PACKAGE_DIR}/blr_sys-0.1.0.crate" -C "${PACKAGE_DIR}" blr_sys-0.1.0
tar -czf "${PACKAGE_DIR}/blr-0.2.0.crate" -C "${PACKAGE_DIR}" blr-0.2.0
rm -rf -- "${PACKAGE_DIR}/blr_sys-0.1.0" "${PACKAGE_DIR}/blr-0.2.0"
: >"${TEMP_DIR}/normal.rm-log"

env PATH="${FAKE_BIN}:${PATH}" FAKE_RM_MODE=pass \
  FAKE_RM_LOG="${TEMP_DIR}/normal.rm-log" bash "${ARTIFACT_SCRIPT}" create \
  --input-dir "${PACKAGE_DIR}" \
  --output-dir "${ARTIFACT_DIR}" \
  --source-sha "${SOURCE_SHA}" \
  --tag "${TAG}"
env PATH="${FAKE_BIN}:${PATH}" FAKE_RM_MODE=pass \
  FAKE_RM_LOG="${TEMP_DIR}/normal.rm-log" bash "${ARTIFACT_SCRIPT}" verify \
  --artifact-dir "${ARTIFACT_DIR}" \
  --source-sha "${SOURCE_SHA}" \
  --tag "${TAG}"
while IFS= read -r owned_path; do
  [[ -n "${owned_path}" && ! -e "${owned_path}" && ! -L "${owned_path}" ]] || {
    echo "normal artifact operation left owned temporary behind: ${owned_path}" >&2
    exit 1
  }
done <"${TEMP_DIR}/normal.rm-log"
[[ -s "${TEMP_DIR}/normal.rm-log" ]] || {
  echo 'normal artifact operations did not exercise temporary cleanup' >&2
  exit 1
}
grep -Fxq "source_sha=${SOURCE_SHA}" "${ARTIFACT_DIR}/release-metadata.txt"
grep -Fxq "tag=${TAG}" "${ARTIFACT_DIR}/release-metadata.txt"
grep -Fxq 'artifact_count=2' "${ARTIFACT_DIR}/release-metadata.txt"
SYS_EXTRACT="${TEMP_DIR}/extract-sys"
BLR_EXTRACT="${TEMP_DIR}/extract-blr"
mkdir -p "${SYS_EXTRACT}" "${BLR_EXTRACT}"
tar -xzf "${ARTIFACT_DIR}/blr_sys-0.1.0.crate" -C "${SYS_EXTRACT}"
tar -xzf "${ARTIFACT_DIR}/blr-0.2.0.crate" -C "${BLR_EXTRACT}"
grep -Fxq 'blr_sys archive fixture' "${SYS_EXTRACT}/blr_sys-0.1.0/Cargo.toml"
grep -Fxq 'blr archive fixture' "${BLR_EXTRACT}/blr-0.2.0/Cargo.toml"

run_cleanup_case() {
  local label="$1" expected_status="$2" mode="$3" input="$4" output="$5"
  local actual_status
  : >"${TEMP_DIR}/${label}.rm-log"
  if env PATH="${FAKE_BIN}:${PATH}" FAKE_RM_MODE="${mode}" \
    FAKE_RM_LOG="${TEMP_DIR}/${label}.rm-log" \
    bash "${ARTIFACT_SCRIPT}" create \
      --input-dir "${input}" --output-dir "${output}" \
      --source-sha "${SOURCE_SHA}" --tag "${TAG}" \
      >"${TEMP_DIR}/${label}.output" 2>&1; then
    actual_status=0
  else
    actual_status=$?
  fi
  [[ "${actual_status}" == "${expected_status}" ]] || {
    echo "${label}: expected status ${expected_status}, got ${actual_status}" >&2
    cat "${TEMP_DIR}/${label}.output" >&2
    exit 1
  }
  grep -Fq 'work directory remains after cleanup' "${TEMP_DIR}/${label}.output" || {
    echo "${label}: missing actual-absence diagnostic" >&2
    cat "${TEMP_DIR}/${label}.output" >&2
    exit 1
  }
  local leftover
  leftover="$(tail -n 1 "${TEMP_DIR}/${label}.rm-log")"
  [[ -n "${leftover}" && -d "${leftover}" ]] || {
    echo "${label}: expected exact owned temporary to remain for cleanup assertion" >&2
    exit 1
  }
  /bin/rm -rf -- "${leftover}"
  [[ ! -e "${leftover}" && ! -L "${leftover}" ]] || {
    echo "${label}: fixture residue remains after exact-path cleanup" >&2
    exit 1
  }
}

run_cleanup_case noop-removal 1 noop "${PACKAGE_DIR}" "${TEMP_DIR}/noop-output"
run_cleanup_case failed-removal 73 fail "${PACKAGE_DIR}" "${TEMP_DIR}/failed-output"
EMPTY_PACKAGE_DIR="${TEMP_DIR}/empty-package"
mkdir -p "${EMPTY_PACKAGE_DIR}"
run_cleanup_case primary-and-cleanup-failure 1 fail \
  "${EMPTY_PACKAGE_DIR}" "${TEMP_DIR}/primary-failure-output"
grep -Fq 'expected exactly two Cargo archives' "${TEMP_DIR}/primary-and-cleanup-failure.output" || {
  echo 'cleanup failure replaced the primary artifact error' >&2
  cat "${TEMP_DIR}/primary-and-cleanup-failure.output" >&2
  exit 1
}
grep -Fq 'failed to remove work directory' "${TEMP_DIR}/primary-and-cleanup-failure.output" || {
  echo 'primary failure suppressed cleanup failure diagnostic' >&2
  cat "${TEMP_DIR}/primary-and-cleanup-failure.output" >&2
  exit 1
}

MUTATED_DIR="${TEMP_DIR}/mutated"
cp -a "${ARTIFACT_DIR}" "${MUTATED_DIR}"
printf '%s\n' mutation >>"${MUTATED_DIR}/blr-0.2.0.crate"
expect_failure 'mutated archive' bash "${ARTIFACT_SCRIPT}" verify \
  --artifact-dir "${MUTATED_DIR}" --source-sha "${SOURCE_SHA}" --tag "${TAG}"

WRONG_SOURCE_DIR="${TEMP_DIR}/wrong-source"
cp -a "${ARTIFACT_DIR}" "${WRONG_SOURCE_DIR}"
expect_failure 'wrong source SHA' bash "${ARTIFACT_SCRIPT}" verify \
  --artifact-dir "${WRONG_SOURCE_DIR}" \
  --source-sha 'fedcba9876543210fedcba9876543210fedcba98' \
  --tag "${TAG}"

WRONG_TAG_DIR="${TEMP_DIR}/wrong-tag"
cp -a "${ARTIFACT_DIR}" "${WRONG_TAG_DIR}"
expect_failure 'wrong release tag' bash "${ARTIFACT_SCRIPT}" verify \
  --artifact-dir "${WRONG_TAG_DIR}" --source-sha "${SOURCE_SHA}" --tag v0.2.1

MISSING_METADATA_DIR="${TEMP_DIR}/missing-metadata"
cp -a "${ARTIFACT_DIR}" "${MISSING_METADATA_DIR}"
rm "${MISSING_METADATA_DIR}/release-metadata.txt"
expect_failure 'missing metadata' bash "${ARTIFACT_SCRIPT}" verify \
  --artifact-dir "${MISSING_METADATA_DIR}" --source-sha "${SOURCE_SHA}" --tag "${TAG}"

for field in source_repository registry format; do
  WRONG_DESTINATION_DIR="${TEMP_DIR}/wrong-${field}"
  cp -a "${ARTIFACT_DIR}" "${WRONG_DESTINATION_DIR}"
  sed -i "s|^${field}=.*|${field}=unapproved|" "${WRONG_DESTINATION_DIR}/release-metadata.txt"
  expect_failure "wrong ${field}" bash "${ARTIFACT_SCRIPT}" verify \
    --artifact-dir "${WRONG_DESTINATION_DIR}" --source-sha "${SOURCE_SHA}" --tag "${TAG}"
done

EXTRA_FILE_DIR="${TEMP_DIR}/extra-file"
cp -a "${ARTIFACT_DIR}" "${EXTRA_FILE_DIR}"
printf '%s\n' unexpected >"${EXTRA_FILE_DIR}/unexpected.txt"
expect_failure 'unexpected artifact file' bash "${ARTIFACT_SCRIPT}" verify \
  --artifact-dir "${EXTRA_FILE_DIR}" --source-sha "${SOURCE_SHA}" --tag "${TAG}"

MISSING_ARCHIVE_DIR="${TEMP_DIR}/missing-archive"
cp -a "${ARTIFACT_DIR}" "${MISSING_ARCHIVE_DIR}"
rm "${MISSING_ARCHIVE_DIR}/blr_sys-0.1.0.crate"
expect_failure 'missing blr_sys archive' bash "${ARTIFACT_SCRIPT}" verify \
  --artifact-dir "${MISSING_ARCHIVE_DIR}" --source-sha "${SOURCE_SHA}" --tag "${TAG}"

SYMLINK_DIR="${TEMP_DIR}/symlink"
cp -a "${ARTIFACT_DIR}" "${SYMLINK_DIR}"
rm "${SYMLINK_DIR}/blr-0.2.0.crate"
ln -s "${ARTIFACT_DIR}/blr-0.2.0.crate" "${SYMLINK_DIR}/blr-0.2.0.crate"
expect_failure 'symlink archive' bash "${ARTIFACT_SCRIPT}" verify \
  --artifact-dir "${SYMLINK_DIR}" --source-sha "${SOURCE_SHA}" --tag "${TAG}"

echo 'release artifact fixture: PASS — artifact metadata/extraction, cleanup absence, and adversarial verification cases passed'
