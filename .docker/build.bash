#!/usr/bin/env bash
#
# Build the repository Docker image.
# Usage: build.bash [TAG] [BUILD_ARGS...]
#
# Caller arguments are forwarded with their boundaries preserved verbatim (quoted
# arrays; no re-splitting or glob reinterpretation).
# Env: BLR_WRAPPER_DRY_RUN=true prints the assembled `docker build` argv (one argument
#      per line) and exits instead of executing it or querying Docker.
set -euo pipefail

die() {
    echo "ERROR: $*" >&2
    exit 2
}

DRY_RUN="${BLR_WRAPPER_DRY_RUN:-false}"
case "${DRY_RUN}" in
    true | TRUE | false | FALSE) ;;
    *) die 'BLR_WRAPPER_DRY_RUN must be true or false' ;;
esac

## Configuration
# Default Docker Hub user (used if user is not logged in)
DEFAULT_DOCKERHUB_USER="andrejorsula"

## If the current user is not in the docker group, all Docker commands will be run as root.
# This check is local-only and deliberately does not contact the daemon.  In particular,
# dry-run must remain useful on hosts without Docker or a running daemon.
WITH_SUDO=()
if ! id -nG 2>/dev/null | tr ' ' '\n' | grep -Fxq docker; then
    echo "INFO: The current user $(id -un) is not detected in the docker group. All Docker commands will be run as root."
    WITH_SUDO=(sudo)
fi

## Determine the name of the image to build (automatically inferred from the current user and repository, or using the default if not available)
# Use an explicit image namespace when supplied.  Preserve the logged-in Docker Hub
# namespace for a real build, but keep dry-run entirely daemon-free.
if [[ "$DRY_RUN" != true && "$DRY_RUN" != TRUE && -z "${DOCKERHUB_USER:-}" ]]; then
    DOCKERHUB_USER="$("${WITH_SUDO[@]}" docker info 2>/dev/null | sed '/Username:/!d;s/.* //' || true)"
fi
DOCKERHUB_USER="${DOCKERHUB_USER:-${DEFAULT_DOCKERHUB_USER}}"
# Get the name of the repository (directory)
SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" &>/dev/null && pwd)"
REPOSITORY_DIR="$(dirname "${SCRIPT_DIR}")"
if [[ -f "${REPOSITORY_DIR}/Dockerfile" ]]; then
    REPOSITORY_NAME="$(basename "${REPOSITORY_DIR}")"
else
    echo >&2 -e "\033[1;31mERROR: Cannot build Docker image because \"${REPOSITORY_DIR}/Dockerfile\" does not exist.\033[0m"
    exit 1
fi
# Combine the user and repository name to form the image name
IMAGE_NAME="${DOCKERHUB_USER}/${REPOSITORY_NAME}"

## Parse TAG and forward additional build arguments
BUILD_ARGS=()
if (( $# > 0 )); then
    if [[ "${1}" != "-"* ]]; then
        IMAGE_NAME="${IMAGE_NAME}:${1}"
        BUILD_ARGS=("${@:2}")
    else
        BUILD_ARGS=("${@}")
    fi
fi

## Build the image
DOCKER_BUILD_CMD=(
    "${WITH_SUDO[@]}"
    docker build
    "${REPOSITORY_DIR}"
    --tag "${IMAGE_NAME}"
    "${BUILD_ARGS[@]}"
)
echo -e "\033[1;90m${DOCKER_BUILD_CMD[*]}\033[0m"
# Dry-run (regression-probe seam): print the exact argv, one element per line, and exit
if [[ "${DRY_RUN,,}" = true ]]; then
    printf "%s\n" "${DOCKER_BUILD_CMD[@]}"
    exit 0
fi
exec "${DOCKER_BUILD_CMD[@]}"
