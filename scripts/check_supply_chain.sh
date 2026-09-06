#!/usr/bin/env bash
# The workflow and pre-commit files plus the local hook installer are parsed semantically by
# the repository-owned strict YAML checker. A missing parser is a hard failure: this gate never downloads
# a parser and never falls back to a text scan that can miss flow maps, quoted keys,
# aliases, duplicate keys, or inline run values.  The checker also enforces immutable
# action/pre-commit refs (40-hex commit SHA), exact Rust/Python inputs (SHA_RE,
# TOOLCHAIN_RE, PYTHON_RE), and --locked on resolver-backed Cargo
# commands. The local pre-commit installer must use the hashed, wheel-only requirements file.
# Docker recipe verification remains in crates/blr/tests/tooling_contract.rs.
set -euo pipefail

# The policy must inspect the checkout that owns this script.  An ambient root
# override lets an attacker run the gate against a decoy tree while the caller
# believes it checked the repository; reject the variable even when it happens
# to contain the right path so CI and local runs have one unambiguous contract.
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
# Keep both the interpreter and checker inside the repository gate contract.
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
