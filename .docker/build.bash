#!/usr/bin/env bash
#
# Build the repository Docker image.
# Usage: build.bash [TAG] [BUILD_ARGS...]
#
# Caller arguments are forwarded with their boundaries preserved verbatim (quoted
# arrays; no re-splitting or glob reinterpretation).
# Env: BLR_WRAPPER_DRY_RUN=true prints the assembled `docker build` argv (one argument
#      per line) and exits instead of executing it.
set -e

## Configuration
# Default Docker Hub user (used if user is not logged in)
DEFAULT_DOCKERHUB_USER="andrejorsula"

## If the current user is not in the docker group, all docker commands will be run as root
WITH_SUDO=()
if ! grep -qi /etc/group -e "docker.*${USER}"; then
    echo "INFO: The current user ${USER} is not detected in the docker group. All docker commands will be run as root."
    WITH_SUDO=(sudo)
fi

## Determine the name of the image to build (automatically inferred from the current user and repository, or using the default if not available)
# Get the current Docker Hub user or use the default
DOCKERHUB_USER="$("${WITH_SUDO[@]}" docker info 2>/dev/null | sed '/Username:/!d;s/.* //')"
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
if [ "${#}" -gt "0" ]; then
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
if [[ "${BLR_WRAPPER_DRY_RUN,,}" = true ]]; then
    printf "%s\n" "${DOCKER_BUILD_CMD[@]}"
    exit 0
fi
exec "${DOCKER_BUILD_CMD[@]}"
