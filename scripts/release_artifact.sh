#!/usr/bin/env bash
#
# Create and verify the release artifact produced after package verification.
# The artifact is deliberately a small, deterministic file set: two Cargo archives,
# their SHA-256 manifest, and source/tag metadata. No registry or network operation
# belongs here.
set -euo pipefail

readonly FORMAT='blr-release-artifact-v2'
readonly SOURCE_REPOSITORY='AndrejOrsula/blr'
readonly REGISTRY='https://crates.io'
readonly SHA256SUM_BIN='/usr/bin/sha256sum'
readonly CMP_BIN='/usr/bin/cmp'
WORK_DIR=''

cleanup() {
  local original_status=$? cleanup_status=0 status
  trap - EXIT
  if remove_work_dir; then
    :
  else
    cleanup_status=$?
  fi
  ((original_status == 0)) || exit "${original_status}"
  ((cleanup_status == 0)) || exit "${cleanup_status}"
}

remove_work_dir() {
  local cleanup_status=0 status
  [[ -n "${WORK_DIR}" ]] || return 0
  if rm -rf -- "${WORK_DIR}"; then
    :
  else
    status=$?
    echo "release artifact: ERROR: failed to remove work directory ${WORK_DIR} (status ${status})" >&2
    cleanup_status=${status}
  fi
  if [[ -e "${WORK_DIR}" || -L "${WORK_DIR}" ]]; then
    echo "release artifact: ERROR: work directory remains after cleanup: ${WORK_DIR}" >&2
    ((cleanup_status != 0)) || cleanup_status=1
  fi
  if ((cleanup_status == 0)); then
    WORK_DIR=''
    return 0
  fi
  return "${cleanup_status}"
}

trap cleanup EXIT

usage() {
  cat >&2 <<'EOF'
usage:
  scripts/release_artifact.sh create --input-dir DIR --output-dir DIR \
    --source-sha SHA --tag TAG
  scripts/release_artifact.sh verify --artifact-dir DIR \
    --source-sha SHA --tag TAG
EOF
}

fail() {
  echo "release artifact: hard failure: $*" >&2
  exit 1
}

require_sha() {
  local value="$1"
  [[ "${value}" =~ ^[0-9a-f]{40}$ ]] || fail "source SHA is not a full lowercase commit SHA"
}

require_tag() {
  local value="$1"
  [[ "${value}" =~ ^v[[:alnum:]][[:alnum:].+_-]*$ ]] || {
    fail "release tag is not a safe v-prefixed tag"
  }
}

require_directory() {
  local directory="$1"
  [[ -d "${directory}" && ! -L "${directory}" ]] || {
    fail "directory is missing or a symlink: ${directory}"
  }
}

require_empty_directory() {
  local directory="$1"
  if [[ -e "${directory}" && -L "${directory}" ]]; then
    fail "output directory must not be a symlink: ${directory}"
  fi
  mkdir -p -- "${directory}"
  require_directory "${directory}"
  local entry
  entry="$(find "${directory}" -mindepth 1 -maxdepth 1 -print -quit)"
  [[ -z "${entry}" ]] || fail "output directory must be empty: ${entry}"
}

discover_entries() {
  local directory="$1"
  local listing="$2"
  if ! find "${directory}" -mindepth 1 -maxdepth 1 -print0 >"${listing}"; then
    fail "failed to inspect directory: ${directory}"
  fi
}

archive_name() {
  local name="$1"
  [[ "${name}" =~ ^blr_sys-[0-9A-Za-z][0-9A-Za-z.+_-]*\.crate$ ]] && return 0
  [[ "${name}" =~ ^blr-[0-9A-Za-z][0-9A-Za-z.+_-]*\.crate$ ]] && return 0
  return 1
}

archive_kind() {
  case "$1" in
    blr_sys-*.crate) printf '%s\n' blr_sys ;;
    blr-*.crate) printf '%s\n' blr ;;
    *) fail "unexpected archive name: $1" ;;
  esac
}

file_hash() {
  local file="$1"
  local result
  [[ -f "${file}" && ! -L "${file}" ]] || fail "artifact entry is not a regular file: ${file}"
  result="$(${SHA256SUM_BIN} -- "${file}")" || fail "failed to hash artifact: ${file}"
  printf '%s\n' "${result%% *}"
}

file_bytes() {
  local file="$1"
  local result
  result="$(wc -c <"${file}")" || fail "failed to size artifact: ${file}"
  result="${result//[[:space:]]/}"
  [[ "${result}" =~ ^[0-9]+$ ]] || fail "invalid artifact byte count: ${file}"
  printf '%s\n' "${result}"
}

collect_archives() {
  local directory="$1"
  local listing="$2"
  local -n sys_path_ref="$3"
  local -n lib_path_ref="$4"
  local -a entries=()
  local path name kind
  mapfile -d '' -t entries <"${listing}"
  (("${#entries[@]}" == 2)) || fail "expected exactly two Cargo archives"
  for path in "${entries[@]}"; do
    [[ -f "${path}" && ! -L "${path}" ]] || fail "archive entry is not a regular file"
    name="${path##*/}"
    archive_name "${name}" || fail "unexpected archive name: ${name}"
    kind="$(archive_kind "${name}")"
    if [[ "${kind}" == blr_sys ]]; then
      [[ -z "${sys_path_ref}" ]] || fail "duplicate blr_sys archive"
      sys_path_ref="${path}"
    else
      [[ -z "${lib_path_ref}" ]] || fail "duplicate blr archive"
      lib_path_ref="${path}"
    fi
  done
  [[ -n "${sys_path_ref}" && -n "${lib_path_ref}" ]] || {
    fail "both blr_sys and blr archives are required"
  }
}

expected_metadata() {
  local source_sha="$1"
  local tag="$2"
  local sys_path="$3"
  local lib_path="$4"
  local sys_name="${sys_path##*/}"
  local lib_name="${lib_path##*/}"
  local sys_hash sys_bytes lib_hash lib_bytes
  sys_hash="$(file_hash "${sys_path}")"
  sys_bytes="$(file_bytes "${sys_path}")"
  lib_hash="$(file_hash "${lib_path}")"
  lib_bytes="$(file_bytes "${lib_path}")"
  cat <<EOF
format=${FORMAT}
source_repository=${SOURCE_REPOSITORY}
registry=${REGISTRY}
source_sha=${source_sha}
tag=${tag}
artifact_count=2
artifact	${sys_name}	${sys_hash}	${sys_bytes}
artifact	${lib_name}	${lib_hash}	${lib_bytes}
EOF
}

expected_sums() {
  local sys_path="$1"
  local lib_path="$2"
  printf '%s  %s\n' "$(file_hash "${sys_path}")" "${sys_path##*/}"
  printf '%s  %s\n' "$(file_hash "${lib_path}")" "${lib_path##*/}"
}

verify_artifact() {
  local directory="$1"
  local source_sha="$2"
  local tag="$3"
  require_sha "${source_sha}"
  require_tag "${tag}"
  require_directory "${directory}"

  local listing archive_listing work sys_path='' lib_path='' path name
  work="$(mktemp -d -t blr-release-artifact.XXXXXX)"
  WORK_DIR="${work}"
  listing="${work}/entries.nul"
  discover_entries "${directory}" "${listing}"
  local -a entries=()
  mapfile -d '' -t entries <"${listing}"
  (("${#entries[@]}" == 4)) || fail "artifact must contain exactly four files"
  for path in "${entries[@]}"; do
    [[ -f "${path}" && ! -L "${path}" ]] || fail "artifact entry is not a regular file"
    name="${path##*/}"
    case "${name}" in
      release-metadata.txt|SHA256SUMS) ;;
      *.crate) ;;
      *) fail "unexpected release artifact file: ${name}" ;;
    esac
  done
  archive_listing="${work}/archives.nul"
  if ! find "${directory}" -mindepth 1 -maxdepth 1 -type f -name '*.crate' -print0 \
    >"${archive_listing}"; then
    fail "failed to inspect Cargo archives: ${directory}"
  fi
  collect_archives "${directory}" "${archive_listing}" sys_path lib_path
  local metadata sums expected_metadata_file expected_sums_file
  metadata="${directory}/release-metadata.txt"
  sums="${directory}/SHA256SUMS"
  [[ -f "${metadata}" && ! -L "${metadata}" ]] || fail "release metadata is missing"
  [[ -f "${sums}" && ! -L "${sums}" ]] || fail "SHA256SUMS is missing"
  expected_metadata_file="${work}/release-metadata.txt"
  expected_sums_file="${work}/SHA256SUMS"
  expected_metadata "${source_sha}" "${tag}" "${sys_path}" "${lib_path}" \
    >"${expected_metadata_file}"
  expected_sums "${sys_path}" "${lib_path}" >"${expected_sums_file}"
  "${CMP_BIN}" -s "${expected_metadata_file}" "${metadata}" || {
    fail "release metadata does not bind source, tag, and archive digests"
  }
  "${CMP_BIN}" -s "${expected_sums_file}" "${sums}" || {
    fail "SHA256SUMS does not match the archive bytes"
  }
  printf 'release artifact: PASS — source %s tag %s; blr_sys and blr archive digests verified\n' \
    "${source_sha}" "${tag}"
}

create_artifact() {
  local input="$1"
  local output="$2"
  local source_sha="$3"
  local tag="$4"
  require_sha "${source_sha}"
  require_tag "${tag}"
  require_directory "${input}"
  require_empty_directory "${output}"
  local work listing sys_path='' lib_path='' path name exit_status
  work="$(mktemp -d -t blr-release-artifact-create.XXXXXX)"
  WORK_DIR="${work}"
  listing="${work}/entries.nul"
  discover_entries "${input}" "${listing}"
  collect_archives "${input}" "${listing}" sys_path lib_path
  for path in "${sys_path}" "${lib_path}"; do
    name="${path##*/}"
    cp -- "${path}" "${output}/${name}"
  done
  expected_metadata "${source_sha}" "${tag}" "${output}/${sys_path##*/}" \
    "${output}/${lib_path##*/}" >"${output}/release-metadata.txt"
  expected_sums "${output}/${sys_path##*/}" "${output}/${lib_path##*/}" >"${output}/SHA256SUMS"
  if remove_work_dir; then
    :
  else
    exit_status=$?
    exit "${exit_status}"
  fi
  verify_artifact "${output}" "${source_sha}" "${tag}"
}

main() {
  [[ $# -ge 1 ]] || { usage; exit 2; }
  local mode="$1"
  shift
  local input='' output='' directory='' source_sha='' tag='' key value
  while (($#)); do
    [[ $# -ge 2 ]] || { usage; exit 2; }
    key="$1"
    value="$2"
    shift 2
    case "${key}" in
      --input-dir) [[ -z "${input}" ]] || fail "duplicate --input-dir"; input="${value}" ;;
      --output-dir) [[ -z "${output}" ]] || fail "duplicate --output-dir"; output="${value}" ;;
      --artifact-dir) [[ -z "${directory}" ]] || fail "duplicate --artifact-dir"; directory="${value}" ;;
      --source-sha) [[ -z "${source_sha}" ]] || fail "duplicate --source-sha"; source_sha="${value}" ;;
      --tag) [[ -z "${tag}" ]] || fail "duplicate --tag"; tag="${value}" ;;
      *) usage; exit 2 ;;
    esac
  done
  case "${mode}" in
    create)
      [[ -n "${input}" && -n "${output}" && -n "${source_sha}" && -n "${tag}" ]] || {
        usage
        exit 2
      }
      [[ -z "${directory}" ]] || fail "--artifact-dir is only valid for verify"
      create_artifact "${input}" "${output}" "${source_sha}" "${tag}"
      ;;
    verify)
      [[ -n "${directory}" && -n "${source_sha}" && -n "${tag}" ]] || {
        usage
        exit 2
      }
      [[ -z "${input}" && -z "${output}" ]] || fail "create options are only valid for create"
      verify_artifact "${directory}" "${source_sha}" "${tag}"
      ;;
    *) usage; exit 2 ;;
  esac
}

main "$@"
