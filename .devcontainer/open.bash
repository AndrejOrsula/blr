#!/usr/bin/env bash
# Usage: open.bash [WORKSPACE_FOLDER]
# BLR_WRAPPER_DRY_RUN=true prints one argument per line without starting VS Code.
set -euo pipefail

die() {
    echo "ERROR: $*" >&2
    exit 2
}

DRY_RUN="${BLR_WRAPPER_DRY_RUN:-false}"
case "$DRY_RUN" in
    true | TRUE | false | FALSE) ;;
    *) die 'BLR_WRAPPER_DRY_RUN must be true or false' ;;
esac

SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" &>/dev/null && pwd)"
REPOSITORY_DIR="$(dirname "${SCRIPT_DIR}")"

if (( $# > 0 )); then
    WORKSPACE_FOLDER="$1"
else
    WORKSPACE_FOLDER="$(grep -Po '"workspaceFolder":.*?[^\\]",' "${SCRIPT_DIR}/devcontainer.json" | cut -d'"' -f4 || true)"
    if [[ -z "${WORKSPACE_FOLDER}" ]]; then
        WORKSPACE_FOLDER="/"
    fi
fi

[[ "${WORKSPACE_FOLDER}" != *[[:cntrl:]]* ]] ||
    die 'workspace folder must not contain control characters'
[[ "${WORKSPACE_FOLDER}" != *//* ]] ||
    die 'workspace folder must not contain repeated slashes'

# VS Code needs the path in hex. Coreutils supplies od, and -v preserves repeated bytes.
CODE_REMOTE_CMD=(
    code --remote
    "dev-container+$(printf "%s" "${REPOSITORY_DIR}" | od -An -v -tx1 | tr -d "[:space:]")"
    "${WORKSPACE_FOLDER}"
)
echo -e "\033[1;90m${CODE_REMOTE_CMD[*]}\033[0m"
if [[ "${DRY_RUN,,}" = true ]]; then
    printf "%s\n" "${CODE_REMOTE_CMD[@]}"
    exit 0
fi
exec "${CODE_REMOTE_CMD[@]}"
