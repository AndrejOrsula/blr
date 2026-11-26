#!/usr/bin/env bash
# Usage: build.bash [TAG] [BUILD_ARGS...]
# BLR_WRAPPER_DRY_RUN=true prints each build argument on its own line without calling Docker.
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

DEFAULT_DOCKERHUB_USER="andrejorsula"

WITH_SUDO=()
if ! id -nG 2>/dev/null | tr ' ' '\n' | grep -Fxq docker; then
    echo "INFO: The current user $(id -un) is not detected in the docker group. All Docker commands will be run as root."
    WITH_SUDO=(sudo)
fi

# Look up the signed-in Docker Hub user only for a real build.
if [[ "$DRY_RUN" != true && "$DRY_RUN" != TRUE && -z "${DOCKERHUB_USER:-}" ]]; then
    DOCKERHUB_USER="$("${WITH_SUDO[@]}" docker info 2>/dev/null | sed '/Username:/!d;s/.* //' || true)"
fi
DOCKERHUB_USER="${DOCKERHUB_USER:-${DEFAULT_DOCKERHUB_USER}}"
SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" &>/dev/null && pwd)"
REPOSITORY_DIR="$(dirname "${SCRIPT_DIR}")"
if [[ -f "${REPOSITORY_DIR}/Dockerfile" ]]; then
    REPOSITORY_NAME="$(basename "${REPOSITORY_DIR}")"
else
    echo >&2 -e "\033[1;31mERROR: Cannot build Docker image because \"${REPOSITORY_DIR}/Dockerfile\" does not exist.\033[0m"
    exit 1
fi
IMAGE_NAME="${DOCKERHUB_USER}/${REPOSITORY_NAME}"

BUILD_ARGS=()
if (( $# > 0 )); then
    if [[ "${1}" != "-"* ]]; then
        IMAGE_NAME="${IMAGE_NAME}:${1}"
        BUILD_ARGS=("${@:2}")
    else
        BUILD_ARGS=("${@}")
    fi
fi

DOCKER_BUILD_CMD=(
    "${WITH_SUDO[@]}"
    docker build
    "${REPOSITORY_DIR}"
    --tag "${IMAGE_NAME}"
    "${BUILD_ARGS[@]}"
)
echo -e "\033[1;90m${DOCKER_BUILD_CMD[*]}\033[0m"
if [[ "${DRY_RUN,,}" = true ]]; then
    printf "%s\n" "${DOCKER_BUILD_CMD[@]}"
    exit 0
fi
exec "${DOCKER_BUILD_CMD[@]}"
