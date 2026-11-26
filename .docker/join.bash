#!/usr/bin/env bash
# Usage: join.bash [--trusted-local-confirm I_UNDERSTAND] [CONTAINER_NAME_SUFFIX] [CMD...]
# DOCKER_EXEC_OPTS accepts space-separated flags after trusted-local confirmation.
# The image fixes the container user. Both -u and --user are rejected.
# BLR_WRAPPER_DRY_RUN=true prints one argument per line without contacting Docker.
set -euo pipefail

die() {
    echo "ERROR: $*" >&2
    exit 2
}

reject_control_chars() {
    local name="$1"
    local value="$2"
    [[ "$value" != *[[:cntrl:]]* ]] || die "$name must not contain control characters"
}

DRY_RUN="${BLR_WRAPPER_DRY_RUN:-false}"
TRUSTED_LOCAL="${BLR_TRUSTED_LOCAL:-false}"
case "$DRY_RUN" in
    true | TRUE | false | FALSE) ;;
    *) die 'BLR_WRAPPER_DRY_RUN must be true or false' ;;
esac
case "$TRUSTED_LOCAL" in
    true | TRUE | false | FALSE) ;;
    *) die 'BLR_TRUSTED_LOCAL must be true or false' ;;
esac

DEFAULT_REPOSITORY_NAME="blr"
if [[ -v DOCKER_EXEC_OPTS ]]; then
    DOCKER_EXEC_OPTS_WAS_SET=true
    reject_control_chars DOCKER_EXEC_OPTS "$DOCKER_EXEC_OPTS"
else
    DOCKER_EXEC_OPTS_WAS_SET=false
    DOCKER_EXEC_OPTS=$'\n    --interactive\n    --tty\n'
fi
DEFAULT_CMD="bash"

# Each invocation needs its own confirmation by argument or prompt.
TRUSTED_LOCAL_CONFIRM_ARGUMENT=""
while (( $# > 0 )); do
    case "$1" in
        --trusted-local-confirm)
            (( $# >= 2 )) || die 'missing value for --trusted-local-confirm'
            TRUSTED_LOCAL_CONFIRM_ARGUMENT="$2"
            shift 2
            ;;
        --trusted-local-confirm=*)
            TRUSTED_LOCAL_CONFIRM_ARGUMENT="${1#*=}"
            shift
            ;;
        --)
            shift
            break
            ;;
        *)
            break
            ;;
    esac
done
reject_control_chars BLR_TRUSTED_LOCAL_CONFIRM_ARGUMENT "$TRUSTED_LOCAL_CONFIRM_ARGUMENT"

# Check overrides before contacting Docker.
DOCKER_EXEC_OPT_ARGS=()
read -r -a DOCKER_EXEC_OPT_ARGS <<<"${DOCKER_EXEC_OPTS//$'\n'/ }"
for option in "${DOCKER_EXEC_OPT_ARGS[@]}"; do
    case "$option" in
        -u | -u* | --user | --user=*)
            die 'DOCKER_EXEC_OPTS must not contain -u or --user; container identity is fixed by the image'
            ;;
    esac
done
if [[ "$DOCKER_EXEC_OPTS_WAS_SET" == true ]]; then
    printf '%s\n' \
        'WARNING: DOCKER_EXEC_OPTS requests trusted-local Docker exec capability.' \
        'WARNING: arbitrary exec options can expand access to the running container.' >&2
    [[ "$TRUSTED_LOCAL" == true || "$TRUSTED_LOCAL" == TRUE ]] ||
        die 'set BLR_TRUSTED_LOCAL=true to request custom Docker exec options'
    if [[ -n "${BLR_TRUSTED_LOCAL_CONFIRM+x}" ]]; then
        die 'exported trusted-local confirmation is not accepted; use --trusted-local-confirm I_UNDERSTAND for this command only'
    elif [[ -n "$TRUSTED_LOCAL_CONFIRM_ARGUMENT" ]]; then
        [[ "$TRUSTED_LOCAL_CONFIRM_ARGUMENT" == I_UNDERSTAND ]] ||
            die '--trusted-local-confirm must equal I_UNDERSTAND'
        echo 'INFO: trusted-local confirmation accepted.' >&2
    elif [[ -t 0 && -t 1 && -r /dev/tty ]]; then
        printf '%s' 'Type I_UNDERSTAND as confirmation: ' >&2
        read -r BLR_INTERACTIVE_CONFIRMATION </dev/tty
        [[ "$BLR_INTERACTIVE_CONFIRMATION" == I_UNDERSTAND ]] ||
            die 'trusted-local confirmation did not match I_UNDERSTAND'
        echo 'INFO: trusted-local confirmation accepted.' >&2
    else
        die 'trusted-local confirmation required: use --trusted-local-confirm I_UNDERSTAND'
    fi
fi

WITH_SUDO=()
if ! id -nG 2>/dev/null | tr ' ' '\n' | grep -Fxq docker; then
    echo "INFO: The current user $(id -un) is not detected in the docker group. All Docker commands will be run as root."
    WITH_SUDO=(sudo)
fi

SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" &>/dev/null && pwd)"
REPOSITORY_DIR="$(dirname "${SCRIPT_DIR}")"
if [[ -f "${REPOSITORY_DIR}/Dockerfile" ]]; then
    CONTAINER_NAME="$(basename "${REPOSITORY_DIR}")"
else
    CONTAINER_NAME="${DEFAULT_REPOSITORY_NAME}"
fi
[[ "${CONTAINER_NAME}" =~ ^[[:alnum:]][[:alnum:]_.-]*$ ]] ||
    die 'CONTAINER_NAME contains unsupported characters'
CONTAINER_NAME_SUFFIX=""

CMD=()
if [ "${#}" -gt "0" ]; then
    if [[ "${1}" =~ ^[0-9]+$ ]]; then
        CONTAINER_NAME_SUFFIX="${1}"
        if [ "${#}" -gt "1" ]; then
            CMD=("${@:2}")
        else
            CMD=("${DEFAULT_CMD}")
        fi
    else
        CMD=("${@}")
    fi
else
    CMD=("${DEFAULT_CMD}")
fi

if [[ "${DRY_RUN,,}" = true ]]; then
    if [ "${CONTAINER_NAME_SUFFIX}" = "0" ]; then
        CONTAINER_NAME_SUFFIX=""
    fi
    CONTAINER_NAME="${CONTAINER_NAME}${CONTAINER_NAME_SUFFIX}"
else
    # Only exact container names and their numeric suffixes are eligible.
    if RUNNING_CONTAINERS=$("${WITH_SUDO[@]}" docker container list --format "{{.Names}}"); then
        :
    else
        DOCKER_LIST_STATUS=$?
        echo "ERROR: Docker container list failed (exit ${DOCKER_LIST_STATUS}); cannot determine active containers." >&2
        exit "$DOCKER_LIST_STATUS"
    fi
    MATCHING_CONTAINERS=()
    while IFS= read -r candidate; do
        [[ -n "${candidate}" ]] || continue
        [[ "${candidate}" =~ ^[[:alnum:]][[:alnum:]_.-]*$ ]] || continue
        if [[ "${candidate}" == "${CONTAINER_NAME}" ]]; then
            MATCHING_CONTAINERS+=("${candidate}")
        elif [[ "${candidate}" == "${CONTAINER_NAME}"* ]]; then
            candidate_suffix="${candidate:${#CONTAINER_NAME}}"
            if [[ -n "${candidate_suffix}" && "${candidate_suffix}" != *[!0-9]* ]]; then
                MATCHING_CONTAINERS+=("${candidate}")
            fi
        fi
    done <<<"${RUNNING_CONTAINERS}"
    if ((${#MATCHING_CONTAINERS[@]} > 0)); then
        RUNNING_CONTAINERS="$(printf '%s\n' "${MATCHING_CONTAINERS[@]}")"
    else
        RUNNING_CONTAINERS=""
    fi
    RUNNING_CONTAINERS_COUNT=$(printf '%s\n' "${RUNNING_CONTAINERS}" | wc -w)
    if [ "${RUNNING_CONTAINERS_COUNT}" -eq "0" ]; then
        echo >&2 -e "\033[1;31mERROR: There are no active containers with the name \"${CONTAINER_NAME}\". Start the container first before attempting to join it.\033[0m"
        exit 1
    fi

    print_running_containers_and_usage() {
        RUNNING_CONTAINERS=$(echo "${RUNNING_CONTAINERS}" | sort --version-sort)
        echo >&2 "Active *${CONTAINER_NAME}* containers:"
        i=0
        echo "${RUNNING_CONTAINERS}" | while read -r line; do
            echo >&2 -e "\t${i}: ${line}"
            i=$((i + 1))
        done
        echo >&2 "Usage: ${0} [CONTAINER_NAME_SUFFIX] [CMD]"
    }
    if [[ -n "${CONTAINER_NAME_SUFFIX}" ]]; then
        if [ "${CONTAINER_NAME_SUFFIX}" -eq "0" ]; then
            CONTAINER_NAME_SUFFIX=""
        fi
        requested_container="${CONTAINER_NAME}${CONTAINER_NAME_SUFFIX}"
        matched_container="$(printf '%s\n' "${RUNNING_CONTAINERS}" | grep -Fx -- "${requested_container}" | head -n1 || :)"
        if [[ -z "${matched_container}" ]]; then
            echo >&2 -e "\033[1;31mERROR: Invalid argument \"${CONTAINER_NAME_SUFFIX}\" — there is no active container with the name \"${CONTAINER_NAME}${CONTAINER_NAME_SUFFIX}\".\033[0m"
            print_running_containers_and_usage
            exit 2
        fi
        CONTAINER_NAME="${matched_container}"
    else
        if [ "${RUNNING_CONTAINERS_COUNT}" -gt "1" ]; then
            echo >&2 -e "\033[1;31mERROR: More than one active *${CONTAINER_NAME}* container. Specify the suffix of the container name as the first argument.\033[0m"
            print_running_containers_and_usage
            exit 2
        else
            CONTAINER_NAME="${RUNNING_CONTAINERS}"
        fi
    fi
fi

DOCKER_EXEC_CMD=(
    "${WITH_SUDO[@]}"
    docker exec
    "${DOCKER_EXEC_OPT_ARGS[@]}"
    "${CONTAINER_NAME}"
    "${CMD[@]}"
)
echo -e "\033[1;90m${DOCKER_EXEC_CMD[*]}\033[0m"
if [[ "${DRY_RUN,,}" = true ]]; then
    printf "%s\n" "${DOCKER_EXEC_CMD[@]}"
    exit 0
fi
exec "${DOCKER_EXEC_CMD[@]}"
