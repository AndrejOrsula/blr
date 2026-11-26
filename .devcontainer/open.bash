#!/usr/bin/env bash
#
# Open this repository as a VS Code Dev Container.
# Usage: open.bash [WORKSPACE_FOLDER]
#
# The workspace-folder argument is forwarded with its boundaries preserved verbatim.
# Env: BLR_WRAPPER_DRY_RUN=true prints the assembled `code --remote` argv (one argument
#      per line) and exits instead of executing it.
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

# Select the workspace folder.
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

# Encode the repository path as lowercase hex for the remote authority. `od` is in coreutils;
# unlike `xxd`, it is available in minimal images. `-v` prevents repeated lines from folding.
CODE_REMOTE_CMD=(
    code --remote
    "dev-container+$(printf "%s" "${REPOSITORY_DIR}" | od -An -v -tx1 | tr -d "[:space:]")"
    "${WORKSPACE_FOLDER}"
)
echo -e "\033[1;90m${CODE_REMOTE_CMD[*]}\033[0m"
# Dry-run: print the exact argv, one element per line, then exit.
if [[ "${DRY_RUN,,}" = true ]]; then
    printf "%s\n" "${CODE_REMOTE_CMD[@]}"
    exit 0
fi
exec "${CODE_REMOTE_CMD[@]}"
