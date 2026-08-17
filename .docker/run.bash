#!/usr/bin/env bash
#
# Run the repository Docker image.
# Usage: run.bash [-v HOST_DIR:DOCKER_DIR[:OPTIONS]] [-e ENV=VALUE] [TAG] [CMD...]
#
# Caller arguments are forwarded with their boundaries preserved verbatim (quoted
# arrays; no re-splitting or glob reinterpretation).
#
# Environment knobs:
#   ENABLE_GPU=true|false    Default true. GPU flags are added only for hardware that is
#                            actually usable: NVIDIA (container toolkit / nvidia runtime)
#                            when detected, otherwise `/dev/dri` render nodes when they
#                            exist. A machine without GPU devices runs without GPU flags
#                            instead of failing on a missing mount. `ENABLE_GPU=false` is
#                            the explicit opt-out for host-only/docs/codegen work;
#                            `ENABLE_GPU_FORCE_NVIDIA=true|false` overrides NVIDIA
#                            detection.
#   ENABLE_GUI=true|false    Default false: X11 forwarding volumes/environment.
#   IMAGE_NAME/CONTAINER_NAME/DOCKER_RUN_OPTS  Override the image, container name, or
#                            the whitespace-separated base `docker run` flags.
#   BLR_WRAPPER_DRY_RUN=true Print the assembled `docker run` argv (one argument per
#                            line) and exit without executing it. Dry-run never contacts
#                            a remote registry and tolerates a missing Docker daemon.
set -e

SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" &>/dev/null && pwd)"
REPOSITORY_DIR="$(dirname "${SCRIPT_DIR}")"

## Configuration
# Default Docker Hub user and repository name (used if inferred image is not available)
DEFAULT_DOCKERHUB_USER="andrejorsula"
DEFAULT_REPOSITORY_NAME="blr"
# Flags for running the container (a deliberately whitespace-separated string; it is
# split into single-flag arguments below without glob reinterpretation)
DOCKER_RUN_OPTS="${DOCKER_RUN_OPTS:-
    --interactive
    --tty
    --rm
    --network host
    --ipc host
}"
# Flags for enabling GPU and GUI (X11) inside the container
ENABLE_GPU="${ENABLE_GPU:-true}"
ENABLE_GUI="${ENABLE_GUI:-false}"
# List of volumes to mount (can be updated by passing -v HOST_DIR:DOCKER_DIR:OPTIONS)
CUSTOM_VOLUMES=(
    "/etc/localtime:/etc/localtime:ro"
)
# List of environment variables to set (can be updated by passing -e ENV=VALUE)
CUSTOM_ENVS=(
)

## If the current user is not in the docker group, all docker commands will be run as root
WITH_SUDO=()
if ! grep -qi /etc/group -e "docker.*${USER}"; then
    echo "INFO: The current user ${USER} is not detected in the docker group. All docker commands will be run as root."
    WITH_SUDO=(sudo)
fi

## Determine the name of the image to run (automatically inferred from the current user and repository, or using the default if not available)
# Get the current Docker Hub user or use the default
DOCKERHUB_USER="$("${WITH_SUDO[@]}" docker info 2>/dev/null | sed '/Username:/!d;s/.* //')"
DOCKERHUB_USER="${DOCKERHUB_USER:-${DEFAULT_DOCKERHUB_USER}}"
# Get the name of the repository (directory) or use the default
if [[ -f "${REPOSITORY_DIR}/Dockerfile" ]]; then
    REPOSITORY_NAME="$(basename "${REPOSITORY_DIR}")"
else
    REPOSITORY_NAME="${REPOSITORY_NAME:-${DEFAULT_REPOSITORY_NAME}}"
fi
# Combine the user and repository name to form the image name
IMAGE_NAME="${IMAGE_NAME:-"${DOCKERHUB_USER}/${REPOSITORY_NAME}"}"
# Determine if such image exists (either locally or on Docker Hub), otherwise use the
# default image name (dry-run decides from the local check alone — no registry contact)
if [[ -z "$("${WITH_SUDO[@]}" docker images -q "${IMAGE_NAME}" 2>/dev/null)" ]] ||
    { [[ "${BLR_WRAPPER_DRY_RUN,,}" != true ]] &&
        [[ -z "$(curl -fsSL "https://registry.hub.docker.com/v2/repositories/${IMAGE_NAME}" 2>/dev/null)" ]]; }; then
    IMAGE_NAME="${DOCKERHUB_USER}/${DEFAULT_REPOSITORY_NAME}"
fi

## Use the provided container name or generate a unique one
if [ -z "${CONTAINER_NAME}" ]; then
    # Select the container name based on the image name
    CONTAINER_NAME="${IMAGE_NAME##*/}"
    # If the container name is already in use, append a unique (incremental) numerical suffix
    if "${WITH_SUDO[@]}" docker container list --all --format "{{.Names}}" 2>/dev/null | grep -qi "${CONTAINER_NAME}"; then
        CONTAINER_NAME="${CONTAINER_NAME}1"
        while "${WITH_SUDO[@]}" docker container list --all --format "{{.Names}}" 2>/dev/null | grep -qi "${CONTAINER_NAME}"; do
            CONTAINER_NAME="${CONTAINER_NAME%?}$((${CONTAINER_NAME: -1} + 1))"
        done
    fi
fi
## Split the base run options into single-flag arguments and prepend the container name
read -r -a DOCKER_RUN_OPT_ARGS <<<"${DOCKER_RUN_OPTS//$'\n'/ }"
DOCKER_RUN_OPT_ARGS=(--name "${CONTAINER_NAME}" "${DOCKER_RUN_OPT_ARGS[@]}")

## Parse volumes and environment variables
while getopts ":v:e:" opt; do
    case "${opt}" in
        v) CUSTOM_VOLUMES+=("${OPTARG}") ;;
        e) CUSTOM_ENVS+=("${OPTARG}") ;;
        *)
            echo >&2 "Usage: ${0} [-v HOST_DIR:DOCKER_DIR:OPTIONS] [-e ENV=VALUE] [TAG] [CMD]"
            exit 2
            ;;
    esac
done
shift "$((OPTIND - 1))"

## Parse TAG and CMD positional arguments
CMD=()
if [ "${#}" -gt "0" ]; then
    LOCAL_TAGS="$("${WITH_SUDO[@]}" docker images --format "{{.Tag}}" "${IMAGE_NAME}" 2>/dev/null || true)"
    REMOTE_TAGS=""
    if [[ "${BLR_WRAPPER_DRY_RUN,,}" != true ]]; then
        REMOTE_TAGS="$(curl -fsSL "https://registry.hub.docker.com/v2/repositories/${IMAGE_NAME}/tags" 2>/dev/null | grep -Poe '(?<=(\"name\":\")).*?(?=\")' || true)"
    fi
    # Literal word compare (a regex `=~` on ${1} would let metacharacters in the first
    # CMD word falsely match the tag list and be consumed as TAG).
    TAG_MATCH=false
    while IFS= read -r EXISTING_TAG; do
        if [[ -n "${EXISTING_TAG}" && "${EXISTING_TAG}" == "${1}" ]]; then
            TAG_MATCH=true
            break
        fi
    done <<<"${LOCAL_TAGS}"$'\n'"${REMOTE_TAGS}"
    if [[ "${TAG_MATCH}" == true ]]; then
        # Use the first argument as a tag if such tag exists either locally or on the remote registry
        IMAGE_NAME="${IMAGE_NAME}:${1}"
        CMD=("${@:2}")
    else
        CMD=("${@}")
    fi
fi

## GPU
GPU_OPTS=()
GPU_ENVS=()
if [[ "${ENABLE_GPU,,}" = true ]]; then
    check_nvidia_gpu() {
        if [[ -n "${ENABLE_GPU_FORCE_NVIDIA}" ]]; then
            if [[ "${ENABLE_GPU_FORCE_NVIDIA,,}" = true ]]; then
                echo "INFO: NVIDIA GPU is force-enabled via \`ENABLE_GPU_FORCE_NVIDIA=true\`."
                return 0 # NVIDIA GPU is force-enabled
            else
                echo "INFO: NVIDIA GPU is force-disabled via \`ENABLE_GPU_FORCE_NVIDIA=false\`."
                return 1 # NVIDIA GPU is force-disabled
            fi
        elif ! lshw -C display 2>/dev/null | grep -qi "vendor.*nvidia"; then
            return 1 # NVIDIA GPU is not present
        elif ! command -v nvidia-smi >/dev/null 2>&1; then
            echo >&2 -e "\e[33mWARNING: NVIDIA GPU is detected, but its functionality cannot be verified. This container will not be able to use the GPU. Please install nvidia-utils on the host system or force-enable NVIDIA GPU via \`ENABLE_GPU_FORCE_NVIDIA=true\` environment variable.\e[0m"
            return 1 # NVIDIA GPU is present but nvidia-utils not installed
        elif ! nvidia-smi -L &>/dev/null; then
            echo >&2 -e "\e[33mWARNING: NVIDIA GPU is detected, but it does not seem to be working properly. This container will not be able to use the GPU. Please ensure the NVIDIA drivers are properly installed on the host system.\e[0m"
            return 1 # NVIDIA GPU is present but is not working properly
        else
            return 0 # NVIDIA GPU is present and appears to be working
        fi
    }
    if check_nvidia_gpu; then
        # Enable GPU either via NVIDIA Container Toolkit or NVIDIA Docker (depending on Docker version)
        # Tolerate a missing/stopped daemon (e.g. dry-run on an NVIDIA host): fall back
        # to the modern toolkit flag instead of dying under `set -e`.
        DOCKER_VERSION="$("${WITH_SUDO[@]}" docker version --format '{{.Server.Version}}' 2>/dev/null || true)"
        MIN_VERSION_FOR_TOOLKIT="19.3"
        if [ -z "${DOCKER_VERSION}" ] || [ "$(printf '%s\n' "${MIN_VERSION_FOR_TOOLKIT}" "${DOCKER_VERSION}" | sort -V | head -n1)" = "$MIN_VERSION_FOR_TOOLKIT" ]; then
            GPU_OPTS=(--gpus all)
        else
            GPU_OPTS=(--runtime nvidia)
        fi
        GPU_ENVS=(
            NVIDIA_VISIBLE_DEVICES="all"
            NVIDIA_DRIVER_CAPABILITIES="all"
        )
    elif [[ -e /dev/dri ]]; then
        # Mount the direct rendering devices only when they exist on the host
        GPU_OPTS=(--device=/dev/dri:/dev/dri)
        if [[ $(getent group video) ]]; then
            GPU_OPTS+=(--group-add video)
        fi
    else
        echo "INFO: No usable GPU detected (no NVIDIA GPU, no /dev/dri). The container will run without GPU access (set ENABLE_GPU=false to opt out explicitly)."
    fi
fi

## GUI
GUI_VOLUMES=()
GUI_ENVS=()
if [[ "${ENABLE_GUI,,}" = true ]]; then
    # To enable GUI, make sure processes in the container can connect to the x server
    XAUTH="${TMPDIR:-"/tmp"}/xauth_docker_${REPOSITORY_NAME}"
    touch "${XAUTH}"
    chmod a+r "${XAUTH}"
    XAUTH_LIST=$(xauth nlist "${DISPLAY}")
    if [ -n "${XAUTH_LIST}" ]; then
        echo "${XAUTH_LIST}" | sed -e 's/^..../ffff/' | xauth -f "${XAUTH}" nmerge -
    fi
    # GUI-enabling volumes
    GUI_VOLUMES=(
        "${XAUTH}:${XAUTH}"
        "/tmp/.X11-unix:/tmp/.X11-unix"
        "/dev/input:/dev/input"
    )
    # GUI-enabling environment variables
    GUI_ENVS=(
        DISPLAY="${DISPLAY}"
        XAUTHORITY="${XAUTH}"
    )
fi

## Assemble the volume and environment flags (each value stays a single argument)
GPU_ENV_ARGS=()
for entry in "${GPU_ENVS[@]}"; do GPU_ENV_ARGS+=(--env "${entry}"); done
GUI_VOLUME_ARGS=()
for entry in "${GUI_VOLUMES[@]}"; do GUI_VOLUME_ARGS+=(--volume "${entry}"); done
GUI_ENV_ARGS=()
for entry in "${GUI_ENVS[@]}"; do GUI_ENV_ARGS+=(--env "${entry}"); done
CUSTOM_VOLUME_ARGS=()
for entry in "${CUSTOM_VOLUMES[@]}"; do CUSTOM_VOLUME_ARGS+=(--volume "${entry}"); done
CUSTOM_ENV_ARGS=()
for entry in "${CUSTOM_ENVS[@]}"; do CUSTOM_ENV_ARGS+=(--env "${entry}"); done

## Run the container
DOCKER_RUN_CMD=(
    "${WITH_SUDO[@]}"
    docker run
    "${DOCKER_RUN_OPT_ARGS[@]}"
    "${GPU_OPTS[@]}"
    "${GPU_ENV_ARGS[@]}"
    "${GUI_VOLUME_ARGS[@]}"
    "${GUI_ENV_ARGS[@]}"
    "${CUSTOM_VOLUME_ARGS[@]}"
    "${CUSTOM_ENV_ARGS[@]}"
    "${IMAGE_NAME}"
    "${CMD[@]}"
)
echo -e "\033[1;90m${DOCKER_RUN_CMD[*]}\033[0m"
# Dry-run (regression-probe seam): print the exact argv, one element per line, and exit
if [[ "${BLR_WRAPPER_DRY_RUN,,}" = true ]]; then
    printf "%s\n" "${DOCKER_RUN_CMD[@]}"
    exit 0
fi
exec "${DOCKER_RUN_CMD[@]}"
