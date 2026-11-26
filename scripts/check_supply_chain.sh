#!/usr/bin/env bash
# Require a 40-hex commit SHA for actions and hooks, exact Rust and Python versions
# (PYTHON_RE), hashed installer wheels, and --locked for Cargo dependency resolution.
# PyYAML must already be installed to check duplicate keys, aliases and inline commands.
# The Docker recipe checks live in crates/blr/tests/tooling_contract.rs.
set -euo pipefail

# Inspect the checkout that owns this script. Reject an ambient root override,
# even when it names this checkout, so callers cannot redirect the policy to a
# decoy tree.
if [[ ${BLR_SUPPLY_CHAIN_ROOT+x} ]]; then
  echo "ERROR: BLR_SUPPLY_CHAIN_ROOT is unsupported; the policy root is resolved from this script" >&2
  exit 2
fi

SCRIPT_PATH="$(readlink -f -- "${BASH_SOURCE[0]}")"
if [[ -z "${SCRIPT_PATH}" || ! -f "${SCRIPT_PATH}" ]]; then
  echo "ERROR: cannot resolve the supply-chain policy script path" >&2
  exit 2
fi
SCRIPT_DIR="$(cd -- "$(dirname -- "${SCRIPT_PATH}")" && pwd -P)"
REPO_ROOT="$(cd -- "${SCRIPT_DIR}/.." && pwd -P)"
# In particular, do not let an environment variable replace the policy parser
# with an executable that can report success without inspecting the repository.
PYTHON_BIN="python3"
PARSER="${SCRIPT_DIR}/check_supply_chain_yaml.py"
FAILURES=0

fail() {
  echo "ERROR: $*" >&2
  FAILURES=$((FAILURES + 1))
}

if [[ ! -f "${PARSER}" ]]; then
  fail "strict YAML parser is missing: ${PARSER}"
elif ! "${PYTHON_BIN}" "${PARSER}" "${REPO_ROOT}"; then
  fail "strict YAML supply-chain policy failed (parser unavailable or violation found)"
fi

# The local wrapper may use a locally built tag, but an unqualified registry image
# must be treated as a trusted-local capability. Keep this small static tripwire next
# to the runtime guard; the focused local-security test exercises the behavior.
LOCAL_WRAPPER="${REPO_ROOT}/.docker/run.bash"
if [[ -f "${LOCAL_WRAPPER}" ]]; then
  # shellcheck disable=SC2016
  IMAGE_GUARD='"${IMAGE_NAME:-}" =~ @sha256:[0-9a-fA-F]{64}$'
  grep -Fq "${IMAGE_GUARD}" "${LOCAL_WRAPPER}" ||
    fail ".docker/run.bash: mutable image default lacks digest/trusted-local guard"
  grep -Fq 'BLR_TRUSTED_LOCAL_CONFIRM' "${LOCAL_WRAPPER}" ||
    fail ".docker/run.bash: mutable image boundary lacks explicit trusted-local confirmation"
fi

if ((FAILURES)); then
  echo "supply-chain policy: FAIL (${FAILURES} violation(s))" >&2
  exit 1
fi
echo "supply-chain policy: PASS — strict YAML semantics, immutable direct inputs, exact toolchains, pinned pre-commit installer, resolver-backed Cargo commands locked"
