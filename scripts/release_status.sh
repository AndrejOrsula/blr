#!/usr/bin/env bash
#
# crates.io sparse-index classifier for the two-crate release. The endpoint is
# newline-delimited JSON, so a response is useful only when every non-empty line
# is a strict crates.io sparse-index record. Exact-version publication is the only
# published state.
#
# Commands:
#   release_status.sh classify <blr_sys|blr> <version> [index-base]
#   release_status.sh check --sys-version <version> --lib-version <version>
#       [--index-base <url>] [--token-present true|false]
#   release_status.sh wait <blr_sys|blr> <version> [--index-base <url>]
#       [--attempts <n>] [--delay <seconds>]
#
# A valid 200 response without the requested version and a 404 are pending.
# Transport errors, auth errors, rate limits, other HTTP errors, and malformed
# successful responses are hard failures. `check --token-present false` fails
# only when at least one crate is pending; an already-published release is an
# idempotent success without a registry credential.
set -euo pipefail

readonly TRUSTED_PYTHON_BIN='/usr/bin/python3'
readonly TRUSTED_CURL_BIN='/usr/bin/curl'
readonly OFFICIAL_INDEX_BASE='https://index.crates.io'
readonly TRUSTED_CURL_CONNECT_TIMEOUT='10'
readonly TRUSTED_CURL_MAX_TIME='30'

# Test transport injection is deliberately a command-line namespace plus an explicit
# environment acknowledgement. An ambient acknowledgement alone cannot switch a normal
# production command onto an injected executable, including when a workflow runner exports it.
test_mode=false
if [[ "${1:-}" == __test ]]; then
  [[ "${BLR_RELEASE_STATUS_TEST_MODE:-}" == 1 ]] || {
    echo 'release status: hard failure: __test requires BLR_RELEASE_STATUS_TEST_MODE=1' >&2
    exit 2
  }
  test_mode=true
  shift
elif [[ -n "${BLR_RELEASE_STATUS_TEST_MODE+x}" ]]; then
  echo 'release status: hard failure: test mode requires the __test command' >&2
  exit 2
fi

if [[ "${test_mode}" == true ]]; then
  PYTHON_BIN="${PYTHON_BIN:-${TRUSTED_PYTHON_BIN}}"
  CURL_BIN="${CURL_BIN:-${TRUSTED_CURL_BIN}}"
  INDEX_BASE="${CRATES_INDEX_BASE_URL:-${OFFICIAL_INDEX_BASE}}"
  CURL_CONNECT_TIMEOUT="${CURL_CONNECT_TIMEOUT:-${TRUSTED_CURL_CONNECT_TIMEOUT}}"
  CURL_MAX_TIME="${CURL_MAX_TIME:-${TRUSTED_CURL_MAX_TIME}}"
else
  # Production never inherits mutable executable, interpreter, endpoint, or timeout inputs.
  # Reject their presence instead of silently changing the release decision's environment.
  if [[ -n "${PYTHON_BIN+x}" || -n "${PYO3_PYTHON+x}" || -n "${CURL_BIN+x}" \
    || -n "${CRATES_INDEX_BASE_URL+x}" || -n "${CURL_CONNECT_TIMEOUT+x}" \
    || -n "${CURL_MAX_TIME+x}" ]]; then
    echo 'release status: hard failure: production overrides are not permitted' >&2
    exit 2
  fi
  PYTHON_BIN="${TRUSTED_PYTHON_BIN}"
  CURL_BIN="${TRUSTED_CURL_BIN}"
  INDEX_BASE="${OFFICIAL_INDEX_BASE}"
  CURL_CONNECT_TIMEOUT="${TRUSTED_CURL_CONNECT_TIMEOUT}"
  CURL_MAX_TIME="${TRUSTED_CURL_MAX_TIME}"
fi

usage() {
  cat >&2 <<'EOF'
usage:
  scripts/release_status.sh classify <blr_sys|blr> <version> [index-base]
  scripts/release_status.sh check --sys-version <version> --lib-version <version>
      [--index-base <url>] [--token-present true|false]
  scripts/release_status.sh wait <blr_sys|blr> <version> [--index-base <url>]
      [--attempts <n>] [--delay <seconds>]
EOF
}

hard_failure() {
  echo "release status: hard failure: $*" >&2
  return 2
}

index_path() {
  case "$1" in
    blr_sys) printf '%s' 'bl/r_/blr_sys' ;;
    blr) printf '%s' '3/b/blr' ;;
    *) hard_failure "unknown crate '$1' (expected blr_sys or blr)" ;;
  esac
}

validate_index_base() {
  local base="$1"
  if [[ -z "${base}" ]]; then
    hard_failure 'empty sparse-index base URL'
    return 2
  fi
  if [[ "${test_mode}" != true && "${base%/}" != "${OFFICIAL_INDEX_BASE}" ]]; then
    hard_failure "non-official sparse-index base URL is not permitted"
    return 2
  fi
}

validate_classifier_state() {
  case "$1" in
    published|pending) ;;
    *)
      hard_failure "classifier returned an unknown state"
      return 2
      ;;
  esac
}

# classify_index <crate> <version> [index-base]
# Prints exactly `published` or `pending`; returns 2 for a hard failure.
classify_index() {
  local crate="$1"
  local version="$2"
  local base="${3:-${INDEX_BASE}}"
  local path url work body status_file error_file status_code curl_rc result

  if [[ -z "${version}" ]]; then
    hard_failure "empty version for ${crate}"
    return 2
  fi
  validate_index_base "${base}" || return $?
  path="$(index_path "${crate}")" || return $?
  url="${base%/}/${path}"
  work="$(mktemp -d)"
  body="${work}/body"
  status_file="${work}/status"
  error_file="${work}/error"
  curl_rc=0
  "${CURL_BIN}" --disable --silent --show-error --proto '=https' \
    --connect-timeout "${CURL_CONNECT_TIMEOUT}" --max-time "${CURL_MAX_TIME}" \
    --output "${body}" --write-out '%{http_code}' "${url}" \
    >"${status_file}" 2>"${error_file}" || curl_rc=$?

  status_code="$(<"${status_file}")"
  if ((curl_rc != 0)); then
    sed 's/^/  | /' "${error_file}" >&2 || true
    rm -rf "${work}"
    hard_failure "${crate} ${version}: curl exited ${curl_rc}"
    return 2
  fi
  if [[ ! "${status_code}" =~ ^[0-9]{3}$ ]]; then
    rm -rf "${work}"
    hard_failure "${crate} ${version}: malformed HTTP status '${status_code}'"
    return 2
  fi

  case "${status_code}" in
    404)
      rm -rf "${work}"
      printf '%s\n' pending
      return 0
      ;;
    200)
      if ! result="$("${PYTHON_BIN}" -E -s - "${body}" "${crate}" "${version}" <<'PY'
import json
import math
import re
import sys

body_path, expected_name, wanted = sys.argv[1:]

REQUIRED_RECORD_KEYS = {"name", "vers", "deps", "cksum", "features", "yanked"}
OPTIONAL_RECORD_KEYS = {"features2", "links", "rust_version", "pubtime", "v"}
REQUIRED_DEP_KEYS = {
    "name",
    "req",
    "features",
    "optional",
    "default_features",
    "target",
    "kind",
}
OPTIONAL_DEP_KEYS = {"registry"}
HEX_SHA256 = re.compile(r"[0-9a-f]{64}\Z")
NON_EMPTY_STRING = re.compile(r"[^\x00-\x1f\x7f]+\Z")


def invalid(message):
    print(message, file=sys.stderr)
    raise SystemExit(2)


def reject_duplicates(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate JSON object key: {key!r}")
        result[key] = value
    return result


def reject_constant(value):
    raise ValueError(f"non-finite JSON constant: {value}")


def parse_float(value):
    parsed = float(value)
    if not math.isfinite(parsed):
        raise ValueError(f"non-finite JSON number: {value}")
    return parsed


def valid_semver(value):
    if not isinstance(value, str):
        return False
    core_and_build = value.split("+", 1)
    core_and_prerelease = core_and_build[0].split("-", 1)
    core = core_and_prerelease[0]
    parts = core.split(".")
    if len(parts) != 3 or any(not re.fullmatch(r"0|[1-9][0-9]*", part) for part in parts):
        return False
    if len(core_and_build) == 2 and not all(
        re.fullmatch(r"[0-9A-Za-z-]+", item) for item in core_and_build[1].split(".")
    ):
        return False
    if len(core_and_prerelease) == 2:
        identifiers = core_and_prerelease[1].split(".")
        if not all(re.fullmatch(r"[0-9A-Za-z-]+", item) for item in identifiers):
            return False
        if any(item.isdigit() and len(item) > 1 and item.startswith("0") for item in identifiers):
            return False
    return True


def valid_non_empty_string(value):
    return (
        isinstance(value, str)
        and bool(value.strip())
        and bool(NON_EMPTY_STRING.fullmatch(value))
    )


def require_exact_keys(record, required, optional, label):
    keys = set(record)
    missing = required - keys
    unknown = keys - required - optional
    if missing:
        invalid(f"{label}: missing JSON fields: {sorted(missing)!r}")
    if unknown:
        invalid(f"{label}: unknown JSON fields: {sorted(unknown)!r}")


def validate_string_list(value, label):
    if not isinstance(value, list) or not all(valid_non_empty_string(item) for item in value):
        invalid(f"{label}: expected a list of non-empty strings")


def validate_feature_map(value, label):
    if not isinstance(value, dict):
        invalid(f"{label}: expected an object")
    for feature, members in value.items():
        if not valid_non_empty_string(feature):
            invalid(f"{label}: feature names must be non-empty strings")
        validate_string_list(members, f"{label}.{feature}")


def validate_dependency(value, line_number, dependency_number):
    label = f"line {line_number} dependency {dependency_number}"
    if not isinstance(value, dict):
        invalid(f"{label}: expected an object")
    require_exact_keys(value, REQUIRED_DEP_KEYS, OPTIONAL_DEP_KEYS, label)
    if not valid_non_empty_string(value["name"]):
        invalid(f"{label}: name must be a non-empty string")
    if not valid_non_empty_string(value["req"]):
        invalid(f"{label}: req must be a non-empty string")
    validate_string_list(value["features"], f"{label}.features")
    if not isinstance(value["optional"], bool):
        invalid(f"{label}: optional must be a boolean")
    if not isinstance(value["default_features"], bool):
        invalid(f"{label}: default_features must be a boolean")
    if value["target"] is not None and not valid_non_empty_string(value["target"]):
        invalid(f"{label}: target must be null or a non-empty string")
    if value["kind"] not in {"normal", "build", "dev"}:
        invalid(f"{label}: kind is not a supported dependency kind")
    if "registry" in value and value["registry"] is not None:
        if not valid_non_empty_string(value["registry"]):
            invalid(f"{label}: registry must be null or a non-empty string")


def validate_record(record, expected_name, line_number):
    if not isinstance(record, dict):
        invalid(f"line {line_number}: index record is not an object")
    require_exact_keys(
        record,
        REQUIRED_RECORD_KEYS,
        OPTIONAL_RECORD_KEYS,
        f"line {line_number} record",
    )
    if record["name"] != expected_name:
        invalid(f"line {line_number}: invalid sparse-index crate identity")
    if not valid_semver(record["vers"]):
        invalid(f"line {line_number}: invalid sparse-index version")
    if not isinstance(record["deps"], list):
        invalid(f"line {line_number}: deps must be a list")
    for dependency_number, dependency in enumerate(record["deps"], 1):
        validate_dependency(dependency, line_number, dependency_number)
    if not isinstance(record["cksum"], str) or not HEX_SHA256.fullmatch(record["cksum"]):
        invalid(f"line {line_number}: cksum must be a lowercase SHA-256 hex string")
    validate_feature_map(record["features"], f"line {line_number} features")
    if "features2" in record:
        validate_feature_map(record["features2"], f"line {line_number} features2")
    if not isinstance(record["yanked"], bool):
        invalid(f"line {line_number}: yanked must be a boolean")
    for key in ("links", "rust_version", "pubtime"):
        if key in record and record[key] is not None and not valid_non_empty_string(record[key]):
            invalid(f"line {line_number}: {key} must be null or a non-empty string")
    if "v" in record and (not isinstance(record["v"], int) or isinstance(record["v"], bool)):
        invalid(f"line {line_number}: v must be an integer")
    if "v" in record and record["v"] not in {1, 2}:
        invalid(f"line {line_number}: unsupported sparse-index record version")


if not valid_semver(wanted):
    print(f"requested version is not valid SemVer: {wanted!r}", file=sys.stderr)
    raise SystemExit(2)

found = False
records = 0
seen_versions = set()
try:
    with open(body_path, encoding="utf-8", newline="") as response:
        for line_number, line in enumerate(response, 1):
            if not line.strip():
                continue
            try:
                record = json.loads(
                    line,
                    object_pairs_hook=reject_duplicates,
                    parse_constant=reject_constant,
                    parse_float=parse_float,
                )
            except (json.JSONDecodeError, UnicodeError, ValueError) as error:
                print(f"line {line_number}: invalid JSON: {error}", file=sys.stderr)
                raise SystemExit(2) from error
            validate_record(record, expected_name, line_number)
            version = record["vers"]
            if version in seen_versions:
                print(f"line {line_number}: duplicate sparse-index version", file=sys.stderr)
                raise SystemExit(2)
            seen_versions.add(version)
            records += 1
            found = found or version == wanted
except OSError as error:
    print(f"cannot read index response: {error}", file=sys.stderr)
    raise SystemExit(2) from error

if records == 0:
    print("index response has no JSON records", file=sys.stderr)
    raise SystemExit(2)
print("published" if found else "pending")
PY
)"; then
        sed 's/^/  | /' "${error_file}" >&2 || true
        rm -rf "${work}"
        hard_failure "${crate} ${version}: malformed 200 response"
        return 2
      fi
      validate_classifier_state "${result}" || {
        rm -rf "${work}"
        return 2
      }
      rm -rf "${work}"
      printf '%s\n' "${result}"
      return 0
      ;;
    401|403|429|5[0-9][0-9])
      rm -rf "${work}"
      hard_failure "${crate} ${version}: HTTP ${status_code}"
      return 2
      ;;
    *)
      rm -rf "${work}"
      hard_failure "${crate} ${version}: HTTP ${status_code}"
      return 2
      ;;
  esac
}

write_check_outputs() {
  local sys_status="$1"
  local lib_status="$2"
  local any_pending="$3"
  if [[ -n "${GITHUB_OUTPUT:-}" ]]; then
    {
      printf 'sys_status=%s\n' "${sys_status}"
      printf 'lib_status=%s\n' "${lib_status}"
      printf 'any_pending=%s\n' "${any_pending}"
    } >>"${GITHUB_OUTPUT}"
  fi
}

check_versions() {
  local sys_version=''
  local lib_version=''
  local base="${INDEX_BASE}"
  local token_present=''
  local sys_status lib_status any_pending

  while (($#)); do
    case "$1" in
      --sys-version)
        [[ $# -ge 2 ]] || { usage; return 2; }
        sys_version="$2"
        shift 2
        ;;
      --lib-version)
        [[ $# -ge 2 ]] || { usage; return 2; }
        lib_version="$2"
        shift 2
        ;;
      --index-base)
        [[ $# -ge 2 ]] || { usage; return 2; }
        base="$2"
        shift 2
        ;;
      --token-present)
        [[ $# -ge 2 ]] || { usage; return 2; }
        token_present="$2"
        shift 2
        ;;
      --help|-h)
        usage
        return 0
        ;;
      *)
        usage
        return 2
        ;;
    esac
  done

  if [[ -z "${sys_version}" || -z "${lib_version}" ]]; then
    usage
    return 2
  fi
  if [[ -n "${token_present}" && "${token_present}" != true && "${token_present}" != false ]]; then
    hard_failure "--token-present must be true or false"
    return 2
  fi

  sys_status="$(classify_index blr_sys "${sys_version}" "${base}")" || return $?
  validate_classifier_state "${sys_status}" || return $?
  lib_status="$(classify_index blr "${lib_version}" "${base}")" || return $?
  validate_classifier_state "${lib_status}" || return $?
  any_pending=false
  if [[ "${sys_status}" == pending || "${lib_status}" == pending ]]; then
    any_pending=true
  fi
  if [[ "${token_present}" == false && "${any_pending}" == true ]]; then
    hard_failure "registry token is required while a crate version is pending"
    return 2
  fi

  printf 'sys=%s\n' "${sys_status}"
  printf 'lib=%s\n' "${lib_status}"
  printf 'pending=%s\n' "${any_pending}"
  write_check_outputs "${sys_status}" "${lib_status}" "${any_pending}"
}

wait_for_version() {
  [[ $# -ge 2 ]] || { usage; return 2; }
  local crate="$1"
  local version="$2"
  shift 2
  local base="${INDEX_BASE}"
  local attempts=30
  local delay=10
  local result
  while (($#)); do
    case "$1" in
      --index-base)
        [[ $# -ge 2 ]] || { usage; return 2; }
        base="$2"
        shift 2
        ;;
      --attempts)
        [[ $# -ge 2 ]] || { usage; return 2; }
        attempts="$2"
        shift 2
        ;;
      --delay)
        [[ $# -ge 2 ]] || { usage; return 2; }
        delay="$2"
        shift 2
        ;;
      *)
        usage
        return 2
        ;;
    esac
  done
  [[ "${attempts}" =~ ^[1-9][0-9]*$ && "${delay}" =~ ^[0-9]+$ ]] || {
    hard_failure "--attempts must be positive and --delay must be non-negative"
    return 2
  }
  for ((attempt = 1; attempt <= attempts; attempt++)); do
    result="$(classify_index "${crate}" "${version}" "${base}")" || return $?
    if [[ "${result}" == published ]]; then
      printf '%s\n' published
      return 0
    fi
    echo "waiting for ${crate} ${version} on the sparse index (${attempt}/${attempts})" >&2
    if ((attempt < attempts)); then
      sleep "${delay}"
    fi
  done
  hard_failure "${crate} ${version} remained pending after ${attempts} attempts"
  return 2
}

main() {
  [[ $# -gt 0 ]] || { usage; return 2; }
  local command="$1"
  shift
  case "${command}" in
    classify)
      [[ $# -ge 2 && $# -le 3 ]] || { usage; return 2; }
      classify_index "$@"
      ;;
    check)
      check_versions "$@"
      ;;
    wait)
      wait_for_version "$@"
      ;;
    --help|-h)
      usage
      ;;
    *)
      usage
      return 2
      ;;
  esac
}

main "$@"
