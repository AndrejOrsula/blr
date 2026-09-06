#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" &>/dev/null && pwd)"
REPOSITORY_DIR="$(dirname "${SCRIPT_DIR}")"
PYTHON_BIN="${PYO3_PYTHON:-python3}"

# Install the exact runner and dependency set used by CI. The requirement file
# carries a hash for every wheel, and binary-only mode rejects an unreviewed
# source distribution or platform artifact.
"${PYTHON_BIN}" -m pip install --user \
    --disable-pip-version-check --no-cache-dir \
    --require-hashes --only-binary=:all: \
    --requirement "${REPOSITORY_DIR}/scripts/pre_commit_requirements.txt"

# Install local git hooks for this repository
cd "${REPOSITORY_DIR}"
"${PYTHON_BIN}" -m pre_commit install --install-hooks --config "${REPOSITORY_DIR}/.pre-commit-config.yaml"
cd -
