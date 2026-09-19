#!/usr/bin/env bash
# Adversarial fixtures for the release artifact contract.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ARTIFACT_SCRIPT="${SCRIPT_DIR}/release_artifact.sh"
SOURCE_SHA='0123456789abcdef0123456789abcdef01234567'
TAG='v0.2.0'
TEMP_DIR="$(mktemp -d -t blr-release-artifact-fixture.XXXXXX)"
trap 'rm -rf -- "${TEMP_DIR}"' EXIT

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
mkdir -p "${PACKAGE_DIR}"
printf '%s\n' 'blr_sys archive fixture' >"${PACKAGE_DIR}/blr_sys-0.1.0.crate"
printf '%s\n' 'blr archive fixture' >"${PACKAGE_DIR}/blr-0.2.0.crate"

bash "${ARTIFACT_SCRIPT}" create \
  --input-dir "${PACKAGE_DIR}" \
  --output-dir "${ARTIFACT_DIR}" \
  --source-sha "${SOURCE_SHA}" \
  --tag "${TAG}"
bash "${ARTIFACT_SCRIPT}" verify \
  --artifact-dir "${ARTIFACT_DIR}" \
  --source-sha "${SOURCE_SHA}" \
  --tag "${TAG}"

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

echo 'release artifact fixture: PASS — mutation, identity, missing, extra, and symlink cases rejected'
