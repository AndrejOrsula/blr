#!/usr/bin/env bash
#
# Run a trusted-local development container with the repository mounted read/write.
# Usage: dev.bash [--trusted-local-confirm I_UNDERSTAND] [TAG] [CMD...]
# The mount itself is the only additional default; run.bash still keeps private
# namespaces, dropped capabilities, no-new-privileges, and a non-root container UID.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" &>/dev/null && pwd)"
REPOSITORY_DIR="$(dirname "${SCRIPT_DIR}")"
DEV_VOLUME_HOST_DIR="${DEV_VOLUME_HOST_DIR:-${REPOSITORY_DIR}}"
DEV_VOLUME_DOCKER_DIR="${DEV_VOLUME_DOCKER_DIR:-/workspace}"

reject_control_chars() {
    local name="$1"
    local value="$2"
    [[ "$value" != *[[:cntrl:]]* ]] || {
        echo "ERROR: ${name} must not contain control characters" >&2
        exit 2
    }
}

[[ "${DEV_VOLUME_HOST_DIR}" == /* ]] ||
    { echo 'ERROR: development host directory must be an absolute path' >&2; exit 2; }
[[ "${DEV_VOLUME_HOST_DIR}" != *:* ]] ||
    { echo 'ERROR: development host directory must not contain a colon' >&2; exit 2; }
reject_control_chars DEV_VOLUME_HOST_DIR "${DEV_VOLUME_HOST_DIR}"
[[ "${DEV_VOLUME_HOST_DIR}" != *//* ]] ||
    { echo 'ERROR: development host directory must not contain repeated slashes' >&2; exit 2; }
case "${DEV_VOLUME_HOST_DIR}" in
    */../* | */.. | ../* | .. | */./* | */.)
        echo 'ERROR: development host directory must not contain dot path components' >&2
        exit 2
        ;;
esac
[[ -d "${DEV_VOLUME_HOST_DIR}" ]] ||
    { echo "ERROR: development host directory does not exist: ${DEV_VOLUME_HOST_DIR}" >&2; exit 2; }
CANONICAL_DEV_VOLUME_HOST_DIR="$(realpath -e -- "${DEV_VOLUME_HOST_DIR}" 2>/dev/null)" ||
    { echo "ERROR: development host directory does not resolve: ${DEV_VOLUME_HOST_DIR}" >&2; exit 2; }
[[ "${CANONICAL_DEV_VOLUME_HOST_DIR}" == "${DEV_VOLUME_HOST_DIR}" ]] ||
    { echo 'ERROR: development host directory must not contain symlinks or traversal' >&2; exit 2; }
DEV_VOLUME_HOST_DIR="${CANONICAL_DEV_VOLUME_HOST_DIR}"

[[ "${DEV_VOLUME_DOCKER_DIR}" == /* && "${DEV_VOLUME_DOCKER_DIR}" != *:* ]] ||
    { echo 'ERROR: development container mount target must be an absolute path without a colon' >&2; exit 2; }
reject_control_chars DEV_VOLUME_DOCKER_DIR "${DEV_VOLUME_DOCKER_DIR}"
[[ "${DEV_VOLUME_DOCKER_DIR}" != *//* ]] ||
    { echo 'ERROR: development container mount target must not contain repeated slashes' >&2; exit 2; }
case "${DEV_VOLUME_DOCKER_DIR}" in
    / | */../* | */.. | ../* | .. | */./* | */.)
        echo 'ERROR: development container mount target must not contain dot path components or be /' >&2
        exit 2
        ;;
esac

## A read/write source mount is always trusted-local capability.  Preserve the
## caller's explicit values so run.bash performs the single confirmation check,
## while supplying host ownership by default for this development-only mount.
if [[ -z "${BLR_CONTAINER_UID+x}" ]]; then
    BLR_CONTAINER_UID="$(id -u)"
    [[ "${BLR_CONTAINER_UID}" == 0 ]] && BLR_CONTAINER_UID=1000
    export BLR_CONTAINER_UID
fi
if [[ -z "${BLR_CONTAINER_GID+x}" ]]; then
    BLR_CONTAINER_GID="$(id -g)"
    [[ "${BLR_CONTAINER_GID}" == 0 ]] && BLR_CONTAINER_GID=1000
    export BLR_CONTAINER_GID
fi

printf 'Development volume: %s -> %s\n' "${DEV_VOLUME_HOST_DIR}" "${DEV_VOLUME_DOCKER_DIR}" >&2
DEV_CONFIRM_ARGS=()
if (( $# > 0 )); then
    case "$1" in
        --trusted-local-confirm)
            (( $# >= 2 )) || {
                echo 'ERROR: missing value for --trusted-local-confirm' >&2
                exit 2
            }
            DEV_CONFIRM_ARGS=("$1" "$2")
            shift 2
            ;;
        --trusted-local-confirm=*)
            DEV_CONFIRM_ARGS=("$1")
            shift
            ;;
    esac
fi
## The image installs only its MSRV compiler; pinning it keeps the mounted repository's
## rust-toolchain.toml (the CI stable compiler) from making rustup download another toolchain.
exec "${SCRIPT_DIR}/run.bash" \
    "${DEV_CONFIRM_ARGS[@]}" \
    -e "HOME=${DEV_VOLUME_DOCKER_DIR}/.home" \
    -e "CARGO_HOME=${DEV_VOLUME_DOCKER_DIR}/.cargo" \
    -e "RUSTUP_TOOLCHAIN=1.92.0" \
    -v "${DEV_VOLUME_HOST_DIR}:${DEV_VOLUME_DOCKER_DIR}:rw" \
    "$@"
