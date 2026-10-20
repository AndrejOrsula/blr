#!/usr/bin/env bash
# Deterministic fixtures for the stdlib coverage JSON validator.
set -euo pipefail
unset BASH_ENV ENV CDPATH

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PYTHON_BIN="${PYO3_PYTHON:-python3}"
VALIDATOR="${REPO_ROOT}/scripts/validate_coverage_json.py"
FIXTURE_ROOT="$(mktemp -d -t blr-coverage-json-fixture.XXXXXX)"
trap 'rm -rf -- "${FIXTURE_ROOT}"' EXIT

expect_status() {
  local expected_status="$1"
  local metric="$2"
  local report="$3"
  local status
  if env -u PYTHONPATH -u PYTHONSTARTUP -u PYTHONHOME \
    "${PYTHON_BIN}" "${VALIDATOR}" "${metric}" "${report}" \
    >"${FIXTURE_ROOT}/output" 2>&1; then
    status=0
  else
    status=$?
  fi
  if [[ "${status}" -ne "${expected_status}" ]]; then
    echo "${metric} ${report}: expected exit ${expected_status}, got ${status}" >&2
    cat "${FIXTURE_ROOT}/output" >&2
    return 1
  fi
}

printf '%s\n' '{"data":[{"totals":{"lines":{"count":4}}}]}' >"${FIXTURE_ROOT}/valid-line.json"
printf '%s\n' '{"data":[{"totals":{"branches":{"count":2}}}]}' >"${FIXTURE_ROOT}/valid-branch.json"
expect_status 0 line "${FIXTURE_ROOT}/valid-line.json"
expect_status 0 branch "${FIXTURE_ROOT}/valid-branch.json"

printf '%s\n' '{"data":[' >"${FIXTURE_ROOT}/malformed.json"
printf '%s\n' '{"data":[]}' >"${FIXTURE_ROOT}/empty.json"
printf '%s\n' '{"data":[{"totals":{"lines":{"count":0}}}]}' >"${FIXTURE_ROOT}/zero-line.json"
printf '%s\n' '{"data":[{"totals":{"branches":{"count":0}}}]}' >"${FIXTURE_ROOT}/zero-branch.json"
printf '%s\n' '{"data":[{"totals":{"lines":{"count":true}}}]}' >"${FIXTURE_ROOT}/boolean-count.json"
printf '%s\n' '{"data":[{"totals":{"lines":{"count":1,"count":2}}}]}' >"${FIXTURE_ROOT}/duplicate-key.json"

expect_status 1 line "${FIXTURE_ROOT}/malformed.json"
expect_status 1 line "${FIXTURE_ROOT}/empty.json"
expect_status 1 line "${FIXTURE_ROOT}/zero-line.json"
expect_status 1 branch "${FIXTURE_ROOT}/zero-branch.json"
expect_status 1 line "${FIXTURE_ROOT}/boolean-count.json"
expect_status 1 line "${FIXTURE_ROOT}/duplicate-key.json"

echo "coverage JSON validator fixtures: PASS"
