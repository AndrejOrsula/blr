#!/usr/bin/env bash
#
# Run the repository Docker image.
# Usage: run.bash [--trusted-local-confirm I_UNDERSTAND] [-v HOST_DIR:DOCKER_DIR[:OPTIONS]] [-e ENV=VALUE] [TAG] [CMD...]
#
# Safe defaults use private network and IPC namespaces, drop all Linux capabilities,
# enable no-new-privileges, run as a non-root UID, and expose no host devices or X11.
# The read-only /etc/localtime bind is the only safe default host bind. Every other
# bind (including ordinary directories, sockets, and sensitive files), host namespace,
# GPU, GUI, or arbitrary Docker option is a trusted-local capability.
# They require BLR_TRUSTED_LOCAL=true plus either a fresh interactive confirmation
# after the warning or the one-shot `--trusted-local-confirm I_UNDERSTAND` option.
# An exported confirmation variable is never accepted.
#
# Environment knobs:
#   ENABLE_GPU=true|false       Default false; GPU access requires trusted-local mode.
#   ENABLE_GUI=true|false       Default false; X11 access requires trusted-local mode.
#   ENABLE_HOST_NETWORK=true    Default false; host network requires trusted-local mode.
#   ENABLE_HOST_IPC=true        Default false; host IPC requires trusted-local mode.
#   BLR_TRUSTED_LOCAL=true      Enables an explicitly confirmed trusted-local run.
#   --trusted-local-confirm I_UNDERSTAND
#                                One-shot noninteractive trusted-local confirmation.
#   DOCKER_RUN_OPTS             Optional whitespace-separated extra Docker options;
#                                supplying it requires trusted-local confirmation.
#   BLR_CONTAINER_UID/GID        Optional positive non-root numeric identity;
#                                defaults to the image account 1000:1000.
#   BLR_CONTAINER_INTERACTIVE    true (default) allocates stdin and a TTY; false
#                                runs a noninteractive command without either.
#   BLR_WRAPPER_DRY_RUN=true    Print the assembled Docker argv and exit without
#                                contacting Docker or a registry.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" &>/dev/null && pwd)"
REPOSITORY_DIR="$(dirname "${SCRIPT_DIR}")"

die() {
    echo "ERROR: $*" >&2
    exit 2
}

reject_control_chars() {
    local name="$1"
    local value="$2"
    [[ "$value" != *[[:cntrl:]]* ]] || die "$name must not contain control characters"
}

validate_bool() {
    local name="$1"
    local value="$2"
    case "$value" in
        true | TRUE | false | FALSE) ;;
        *) die "$name must be true or false" ;;
    esac
}

DRY_RUN="${BLR_WRAPPER_DRY_RUN:-false}"
CONTAINER_INTERACTIVE="${BLR_CONTAINER_INTERACTIVE:-true}"
TRUSTED_LOCAL="${BLR_TRUSTED_LOCAL:-false}"
ENABLE_GPU="${ENABLE_GPU:-false}"
ENABLE_GUI="${ENABLE_GUI:-false}"
ENABLE_HOST_NETWORK="${ENABLE_HOST_NETWORK:-false}"
ENABLE_HOST_IPC="${ENABLE_HOST_IPC:-false}"
DOCKER_RUN_OPTS="${DOCKER_RUN_OPTS:-}"
validate_bool BLR_WRAPPER_DRY_RUN "$DRY_RUN"
validate_bool BLR_CONTAINER_INTERACTIVE "$CONTAINER_INTERACTIVE"
validate_bool BLR_TRUSTED_LOCAL "$TRUSTED_LOCAL"
validate_bool ENABLE_GPU "$ENABLE_GPU"
validate_bool ENABLE_GUI "$ENABLE_GUI"
validate_bool ENABLE_HOST_NETWORK "$ENABLE_HOST_NETWORK"
validate_bool ENABLE_HOST_IPC "$ENABLE_HOST_IPC"
if [[ -n "${ENABLE_GPU_FORCE_NVIDIA:-}" ]]; then
    validate_bool ENABLE_GPU_FORCE_NVIDIA "$ENABLE_GPU_FORCE_NVIDIA"
fi

## Confirmation is deliberately a command-line capability, not a reusable exported
## environment value. Extract it anywhere in the leading wrapper-option section so
## `-v`/`-e` may precede it without letting the token reach the container command.
TRUSTED_LOCAL_CONFIRM_ARGUMENT=""
WRAPPER_ARGS=()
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
            WRAPPER_ARGS+=("$@")
            shift "$#"
            break
            ;;
        -v | -e)
            WRAPPER_ARGS+=("$1")
            shift
            (( $# > 0 )) && WRAPPER_ARGS+=("$1")
            (( $# > 0 )) && shift
            ;;
        -* )
            WRAPPER_ARGS+=("$1")
            shift
            ;;
        *)
            WRAPPER_ARGS+=("$@")
            shift "$#"
            break
            ;;
    esac
done
set -- "${WRAPPER_ARGS[@]}"
reject_control_chars BLR_TRUSTED_LOCAL_CONFIRM_ARGUMENT "$TRUSTED_LOCAL_CONFIRM_ARGUMENT"

## Parse wrapper-owned options before any Docker or host-device query.
CUSTOM_VOLUMES=("/etc/localtime:/etc/localtime:ro")
CUSTOM_ENVS=()
while getopts ":v:e:" opt; do
    case "$opt" in
        v) CUSTOM_VOLUMES+=("$OPTARG") ;;
        e) CUSTOM_ENVS+=("$OPTARG") ;;
        *) die "usage: $0 [-v HOST_DIR:DOCKER_DIR[:OPTIONS]] [-e ENV=VALUE] [TAG] [CMD...]" ;;
    esac
done
shift "$((OPTIND - 1))"

CUSTOM_RUN_OPTS=()
if [[ -n "$DOCKER_RUN_OPTS" ]]; then
    reject_control_chars DOCKER_RUN_OPTS "$DOCKER_RUN_OPTS"
    read -r -a CUSTOM_RUN_OPTS <<<"${DOCKER_RUN_OPTS//$'\n'/ }"
fi
for entry in "${CUSTOM_ENVS[@]}"; do
    reject_control_chars environment-value "$entry"
done

## Host binds are a deliberately narrow capability.  The one default bind is the
## read-only local timezone file; every caller-supplied bind requires the explicit
## trusted-local confirmation below, including ordinary directories, sockets, and
## sensitive files.  Canonicalize before applying the allowlist so a symlink cannot
## disguise a sensitive source as an innocuous path.
VALIDATED_CUSTOM_VOLUMES=()
validate_bind_volume() {
    local volume="$1"
    local source volume_tail target options canonical

    [[ "$volume" == *:* ]] || die 'host bind must use SOURCE:TARGET[:OPTIONS] syntax'
    source="${volume%%:*}"
    volume_tail="${volume#*:}"
    target="${volume_tail%%:*}"
    options=
    if [[ "$volume_tail" == *:* ]]; then
        options="${volume_tail#*:}"
        [[ "$options" != *:* ]] || die 'host bind options must not contain a colon'
    fi
    [[ "$source" == /* ]] || die 'host bind source must be an absolute path'
    [[ "$target" == /* ]] || die 'host bind target must be an absolute path'
    [[ -n "$source" && -n "$target" ]] || die 'host bind source and target must be non-empty'
    reject_control_chars host-bind-source "$source"
    reject_control_chars host-bind-target "$target"
    reject_control_chars host-bind-options "$options"
    [[ "$source" != *//* ]] || die 'host bind source must not contain repeated slashes'
    [[ "$target" != *//* ]] || die 'host bind target must not contain repeated slashes'
    case "$target" in
        / | */../* | */.. | ../* | .. | */./* | */.)
            die 'host bind target must not contain dot path components or be /'
            ;;
    esac
    canonical="$(realpath -e -- "$source" 2>/dev/null)" ||
        die "host bind source does not resolve: $source"
    [[ "$canonical" == /* ]] || die 'canonical host bind source must be absolute'

    ## Keep the safe default read-only and exact.  `/etc/localtime` is commonly a
    ## symlink into `/usr/share/zoneinfo`, so validate both its requested path and
    ## its canonical destination.  No caller-supplied spelling enters this branch.
    if [[ "$source" == /etc/localtime && "$target" == /etc/localtime &&
        "$options" == ro &&
        ( "$canonical" == /etc/localtime || "$canonical" == /usr/share/zoneinfo/* ) ]]; then
        :
    else
        TRUST_REQUIRED=true
    fi

    if [[ -n "$options" ]]; then
        VALIDATED_VOLUME="${canonical}:${target}:${options}"
    else
        VALIDATED_VOLUME="${canonical}:${target}"
    fi
    VALIDATED_CUSTOM_VOLUMES+=("$VALIDATED_VOLUME")
}

validate_custom_run_options() {
    local option
    for option in "${CUSTOM_RUN_OPTS[@]}"; do
        reject_control_chars DOCKER_RUN_OPTS "$option"
        case "$option" in
            -u | -u* | --user | --user=*)
                die 'DOCKER_RUN_OPTS must not override the enforced non-root container UID'
                ;;
        esac
    done
}

validate_custom_run_options

TRUST_REQUIRED=false
for volume in "${CUSTOM_VOLUMES[@]}"; do
    validate_bind_volume "$volume"
done
CUSTOM_VOLUMES=("${VALIDATED_CUSTOM_VOLUMES[@]}")

if [[ "$TRUSTED_LOCAL" == true || "$TRUSTED_LOCAL" == TRUE ||
    "$ENABLE_GPU" == true || "$ENABLE_GPU" == TRUE ||
    "$ENABLE_GUI" == true || "$ENABLE_GUI" == TRUE ||
    "$ENABLE_HOST_NETWORK" == true || "$ENABLE_HOST_NETWORK" == TRUE ||
    "$ENABLE_HOST_IPC" == true || "$ENABLE_HOST_IPC" == TRUE ||
    "${#CUSTOM_ENVS[@]}" -gt 0 ||
    "${#CUSTOM_RUN_OPTS[@]}" -gt 0 ]]; then
    TRUST_REQUIRED=true
fi

## An unqualified image name resolves through Docker's mutable `latest` behavior
## when it is absent locally.  Permit that local-development boundary only after
## the same explicit trusted-local confirmation used for host capabilities.  Dry
## runs never contact Docker and therefore do not require the confirmation.
if [[ "$DRY_RUN" != true && "$DRY_RUN" != TRUE &&
    ! "${IMAGE_NAME:-}" =~ @sha256:[0-9a-fA-F]{64}$ ]]; then
    TRUST_REQUIRED=true
fi

if [[ "$TRUST_REQUIRED" == true ]]; then
    printf '%s\n' \
        'WARNING: this run requests trusted-local Docker access.' \
        'WARNING: host namespaces, devices, display authorization, or arbitrary Docker options can expose the host to code in this container.' >&2
    if [[ "$TRUSTED_LOCAL" != true && "$TRUSTED_LOCAL" != TRUE ]]; then
        die "set BLR_TRUSTED_LOCAL=true to request trusted-local access"
    fi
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

NETWORK_MODE=bridge
IPC_MODE=private
if [[ "$ENABLE_HOST_NETWORK" == true || "$ENABLE_HOST_NETWORK" == TRUE ]]; then
    NETWORK_MODE=host
fi
if [[ "$ENABLE_HOST_IPC" == true || "$ENABLE_HOST_IPC" == TRUE ]]; then
    IPC_MODE=host
fi

## Keep the safe baseline even when trusted callers add options.  User overrides are
## rejected above, then this is the only user selection sent to Docker.
DOCKER_RUN_OPT_ARGS=()
if [[ "$CONTAINER_INTERACTIVE" == true || "$CONTAINER_INTERACTIVE" == TRUE ]]; then
    DOCKER_RUN_OPT_ARGS+=(--interactive --tty)
fi
DOCKER_RUN_OPT_ARGS+=(
    --rm
    --network "$NETWORK_MODE"
    --ipc "$IPC_MODE"
    --cap-drop ALL
    --security-opt no-new-privileges:true
    "${CUSTOM_RUN_OPTS[@]}"
)

## Use the image's conventional non-root account by default.  An explicit root UID
## is rejected rather than silently rewritten, so callers cannot mistake a privileged
## request for a safe one.  The development wrapper supplies the host UID explicitly
## for its read/write bind and is subject to the same check.
if [[ -n "${BLR_CONTAINER_UID+x}" ]]; then
    CONTAINER_UID="$BLR_CONTAINER_UID"
else
    CONTAINER_UID=1000
fi
if [[ -n "${BLR_CONTAINER_GID+x}" ]]; then
    CONTAINER_GID="$BLR_CONTAINER_GID"
else
    CONTAINER_GID=1000
fi
[[ "$CONTAINER_UID" =~ ^[1-9][0-9]*$ ]] ||
    die 'BLR_CONTAINER_UID must be a positive non-root integer'
[[ "$CONTAINER_GID" =~ ^[1-9][0-9]*$ ]] ||
    die 'BLR_CONTAINER_GID must be a positive non-root integer'
DOCKER_RUN_OPT_ARGS+=(--user "$CONTAINER_UID:$CONTAINER_GID")

## Image names are validated before they reach Docker. No registry lookup occurs.
DEFAULT_DOCKERHUB_USER=andrejorsula
DEFAULT_REPOSITORY_NAME=blr
DOCKERHUB_USER="${DOCKERHUB_USER:-$DEFAULT_DOCKERHUB_USER}"
[[ "$DOCKERHUB_USER" =~ ^[[:alnum:]][[:alnum:]_.-]*$ ]] ||
    die 'DOCKERHUB_USER contains unsupported image-reference characters'
if [[ -f "$REPOSITORY_DIR/Dockerfile" ]]; then
    REPOSITORY_NAME="$(basename "$REPOSITORY_DIR")"
else
    REPOSITORY_NAME="${REPOSITORY_NAME:-$DEFAULT_REPOSITORY_NAME}"
fi
[[ "$REPOSITORY_NAME" =~ ^[[:alnum:]][[:alnum:]_.-]*$ ]] ||
    die 'REPOSITORY_NAME contains unsupported image-reference characters'
IMAGE_NAME="${IMAGE_NAME:-$DOCKERHUB_USER/$REPOSITORY_NAME}"
[[ "$IMAGE_NAME" =~ ^[[:alnum:]][[:alnum:]_.@:/-]*$ ]] ||
    die 'IMAGE_NAME contains unsupported image-reference characters'
if [[ "$IMAGE_NAME" == *@* ]]; then
    [[ "$IMAGE_NAME" =~ @sha256:[0-9a-f]{64}$ ]] ||
        die 'digest-qualified IMAGE_NAME must end with a lowercase sha256 digest'
fi
CONTAINER_NAME_EXPLICIT=false
if [[ -n "${CONTAINER_NAME:-}" ]]; then
    CONTAINER_NAME_EXPLICIT=true
fi
CONTAINER_NAME="${CONTAINER_NAME:-$REPOSITORY_NAME}"
[[ "$CONTAINER_NAME" =~ ^[[:alnum:]][[:alnum:]_.-]*$ ]] ||
    die 'CONTAINER_NAME contains unsupported Docker-name characters'
WITH_SUDO=()
if ! id -nG 2>/dev/null | tr ' ' '\n' | grep -Fxq docker; then
    WITH_SUDO=(sudo)
fi
if [[ "$CONTAINER_NAME_EXPLICIT" == false && "$DRY_RUN" != true && "$DRY_RUN" != TRUE ]]; then
    RUNNING_CONTAINERS="$("${WITH_SUDO[@]}" docker container list --all --format '{{.Names}}' 2>/dev/null || true)"
    if grep -Fxq -- "$CONTAINER_NAME" <<<"$RUNNING_CONTAINERS"; then
        CONTAINER_NAME_BASE="$CONTAINER_NAME"
        CONTAINER_SUFFIX=1
        while grep -Fxq -- "$CONTAINER_NAME_BASE$CONTAINER_SUFFIX" <<<"$RUNNING_CONTAINERS"; do
            CONTAINER_SUFFIX=$((CONTAINER_SUFFIX + 1))
        done
        CONTAINER_NAME="$CONTAINER_NAME_BASE$CONTAINER_SUFFIX"
    fi
fi
DOCKER_RUN_OPT_ARGS+=(--name "$CONTAINER_NAME")

## Recognize a tag only from local Docker metadata. Dry-run never contacts Docker.
CMD=()
if [[ "$#" -gt 0 ]]; then
    TAG_MATCH=false
    if [[ "$DRY_RUN" != true && "$DRY_RUN" != TRUE ]]; then
        LOCAL_TAGS="$("${WITH_SUDO[@]}" docker images --format '{{.Tag}}' "$IMAGE_NAME" 2>/dev/null || true)"
        while IFS= read -r EXISTING_TAG; do
            if [[ -n "$EXISTING_TAG" && "$EXISTING_TAG" == "$1" ]]; then
                TAG_MATCH=true
                break
            fi
        done <<<"$LOCAL_TAGS"
    fi
    if [[ "$TAG_MATCH" == true ]]; then
        [[ "$1" =~ ^[[:alnum:]][[:alnum:]_.-]*$ ]] || die 'local image tag is invalid'
        IMAGE_NAME="$IMAGE_NAME:$1"
        CMD=("${@:2}")
    else
        CMD=("$@")
    fi
fi

## GPU access is opt-in and trusted-local gated above.
GPU_OPTS=()
GPU_ENVS=()
if [[ "$ENABLE_GPU" == true || "$ENABLE_GPU" == TRUE ]]; then
    check_nvidia_gpu() {
        if [[ -n "${ENABLE_GPU_FORCE_NVIDIA:-}" ]]; then
            [[ "$ENABLE_GPU_FORCE_NVIDIA" == true || "$ENABLE_GPU_FORCE_NVIDIA" == TRUE ]]
            return
        fi
        command -v lshw >/dev/null 2>&1 &&
            lshw -C display 2>/dev/null | grep -qi 'vendor.*nvidia' &&
            command -v nvidia-smi >/dev/null 2>&1 &&
            nvidia-smi -L >/dev/null 2>&1
    }
    if check_nvidia_gpu; then
        GPU_OPTS=(--gpus all)
        GPU_ENVS=(NVIDIA_VISIBLE_DEVICES=all NVIDIA_DRIVER_CAPABILITIES=all)
    elif [[ -e /dev/dri ]]; then
        GPU_OPTS=(--device=/dev/dri:/dev/dri)
        if getent group video >/dev/null 2>&1; then
            GPU_OPTS+=(--group-add video)
        fi
    else
        echo 'INFO: no usable GPU detected; running without GPU access.' >&2
    fi
fi

## GUI/X11 access is opt-in and trusted-local gated above. The private Xauth file
## never embeds host shell text from DISPLAY or TMPDIR.
GUI_VOLUMES=()
GUI_ENVS=()
XAUTH=
cleanup_xauth() {
    local original_status=$? cleanup_status=0 status
    trap - EXIT
    if [[ -n "$XAUTH" ]]; then
        if rm -f -- "$XAUTH"; then
            :
        else
            status=$?
            printf 'ERROR: failed to remove owned Xauth file %s (status %s)\n' \
                "$XAUTH" "$status" >&2
            cleanup_status=$status
        fi
        if [[ -e "$XAUTH" || -L "$XAUTH" ]]; then
            printf 'ERROR: owned Xauth file remains after cleanup: %s\n' "$XAUTH" >&2
            ((cleanup_status != 0)) || cleanup_status=1
        fi
    fi
    ((original_status == 0)) || exit "$original_status"
    ((cleanup_status == 0)) || exit "$cleanup_status"
}
if [[ "$ENABLE_GUI" == true || "$ENABLE_GUI" == TRUE ]]; then
    [[ -n "${DISPLAY:-}" ]] || die 'ENABLE_GUI=true requires DISPLAY'
    command -v xauth >/dev/null 2>&1 || die 'ENABLE_GUI=true requires xauth'
    XAUTH="$(mktemp "${TMPDIR:-/tmp}/blr-xauth.XXXXXX")"
    trap cleanup_xauth EXIT
    chmod 600 "$XAUTH"
    XAUTH_LIST="$(xauth nlist "$DISPLAY")" ||
        die 'xauth could not read the current display authorization'
    if [[ -n "$XAUTH_LIST" ]]; then
        printf '%s\n' "$XAUTH_LIST" | sed -e 's/^..../ffff/' | xauth -f "$XAUTH" nmerge -
    fi
    GUI_VOLUMES=("$XAUTH:$XAUTH:ro" '/tmp/.X11-unix:/tmp/.X11-unix:ro')
    GUI_ENVS=("DISPLAY=$DISPLAY" "XAUTHORITY=$XAUTH")
fi

## GUI paths are generated only after the opt-in check above.  They still pass
## through the same canonicalization seam before becoming Docker arguments.
VALIDATED_GUI_VOLUMES=()
for volume in "${GUI_VOLUMES[@]}"; do
    VALIDATED_CUSTOM_VOLUMES=()
    validate_bind_volume "$volume"
    VALIDATED_GUI_VOLUMES+=("${VALIDATED_CUSTOM_VOLUMES[0]}")
done
GUI_VOLUMES=("${VALIDATED_GUI_VOLUMES[@]}")

GPU_ENV_ARGS=()
for entry in "${GPU_ENVS[@]}"; do GPU_ENV_ARGS+=(--env "$entry"); done
GUI_VOLUME_ARGS=()
for entry in "${GUI_VOLUMES[@]}"; do GUI_VOLUME_ARGS+=(--volume "$entry"); done
GUI_ENV_ARGS=()
for entry in "${GUI_ENVS[@]}"; do GUI_ENV_ARGS+=(--env "$entry"); done
CUSTOM_VOLUME_ARGS=()
for entry in "${CUSTOM_VOLUMES[@]}"; do CUSTOM_VOLUME_ARGS+=(--volume "$entry"); done
CUSTOM_ENV_ARGS=()
for entry in "${CUSTOM_ENVS[@]}"; do CUSTOM_ENV_ARGS+=(--env "$entry"); done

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
    "$IMAGE_NAME"
    "${CMD[@]}"
)
printf '\033[1;90m%s\033[0m\n' "${DOCKER_RUN_CMD[*]}"
if [[ "$DRY_RUN" == true || "$DRY_RUN" == TRUE ]]; then
    printf '%s\n' "${DOCKER_RUN_CMD[@]}"
    exit 0
fi
if [[ -n "$XAUTH" ]]; then
    if "${DOCKER_RUN_CMD[@]}"; then
        DOCKER_STATUS=0
    else
        DOCKER_STATUS=$?
    fi
    exit "$DOCKER_STATUS"
fi
exec "${DOCKER_RUN_CMD[@]}"
