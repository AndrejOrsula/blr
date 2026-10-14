#!/usr/bin/env bash
#
# Install Docker and, when requested, NVIDIA Container Toolkit support.
#
# This script changes host state and is intended for an explicitly trusted local
# machine. Every downloaded executable or repository input is saved to a private
# temporary file, checked against a caller-supplied SHA-256 digest, and only then
# consumed. The Docker convenience script is restricted to the reviewed HTTPS
# source below; its digest remains a caller input because that endpoint is mutable.
# The source-specific confirmation is an explicit contract that the caller reviewed
# both the exact URL and digest immediately before execution. Confirmations are
# accepted only from this invocation's arguments or a fresh TTY prompt; exported
# confirmation variables are rejected.
set -euo pipefail
umask 077

die() {
    echo "ERROR: $*" >&2
    exit 2
}

validate_bool() {
    local name="$1"
    local value="$2"
    case "$value" in
        true | TRUE | false | FALSE) ;;
        *) die "$name must be true or false" ;;
    esac
}

reject_control_chars() {
    local name="$1"
    local value="$2"
    [[ "$value" != *[[:cntrl:]]* ]] || die "$name must not contain control characters"
}

INSTALL_CONFIRM_ARGUMENT=""
INSTALL_SOURCE_CONFIRM_ARGUMENT=""
while (( $# > 0 )); do
    case "$1" in
        --confirm)
            (( $# >= 2 )) || die 'missing value for --confirm'
            INSTALL_CONFIRM_ARGUMENT="$2"
            shift 2
            ;;
        --confirm=*)
            INSTALL_CONFIRM_ARGUMENT="${1#*=}"
            shift
            ;;
        --source-confirm)
            (( $# >= 2 )) || die 'missing value for --source-confirm'
            INSTALL_SOURCE_CONFIRM_ARGUMENT="$2"
            shift 2
            ;;
        --source-confirm=*)
            INSTALL_SOURCE_CONFIRM_ARGUMENT="${1#*=}"
            shift
            ;;
        *)
            die 'usage: install_docker.bash [--confirm I_UNDERSTAND] [--source-confirm I_REVIEWED_SOURCE]'
            ;;
    esac
done
reject_control_chars INSTALL_CONFIRM_ARGUMENT "$INSTALL_CONFIRM_ARGUMENT"
reject_control_chars INSTALL_SOURCE_CONFIRM_ARGUMENT "$INSTALL_SOURCE_CONFIRM_ARGUMENT"

if [[ -v BLR_INSTALL_CONFIRM ]]; then
    die 'exported installer confirmation is not accepted; use --confirm I_UNDERSTAND for this command only'
fi
if [[ -v BLR_INSTALL_TRUSTED_SOURCE_CONFIRM ]]; then
    die 'exported source confirmation is not accepted; use --source-confirm I_REVIEWED_SOURCE for this command only'
fi

INSTALL_SKIP_NVIDIA="${BLR_INSTALL_SKIP_NVIDIA:-false}"
INSTALL_SKIP_DOCKER_GROUP="${BLR_INSTALL_SKIP_DOCKER_GROUP:-false}"
validate_bool BLR_INSTALL_SKIP_NVIDIA "$INSTALL_SKIP_NVIDIA"
validate_bool BLR_INSTALL_SKIP_DOCKER_GROUP "$INSTALL_SKIP_DOCKER_GROUP"

DOCKER_INSTALLER_URL="${DOCKER_INSTALLER_URL:-https://get.docker.com}"
DOCKER_INSTALLER_SHA256="${DOCKER_INSTALLER_SHA256:-}"
DOCKER_INSTALLER_SOURCE_CONFIRM="$INSTALL_SOURCE_CONFIRM_ARGUMENT"
reject_control_chars DOCKER_INSTALLER_URL "$DOCKER_INSTALLER_URL"
reject_control_chars DOCKER_INSTALLER_SHA256 "$DOCKER_INSTALLER_SHA256"
[[ "$DOCKER_INSTALLER_URL" == https://get.docker.com ]] ||
    die 'DOCKER_INSTALLER_URL must be exactly the reviewed Docker source https://get.docker.com'
[[ "$DOCKER_INSTALLER_SHA256" =~ ^[[:xdigit:]]{64}$ ]] ||
    die 'DOCKER_INSTALLER_SHA256 must be a reviewed 64-hex digest'

printf '%s\n' \
    'WARNING: this installer changes host Docker, package-manager, service, and group state.' \
    'WARNING: run it only on a trusted machine after reviewing every URL and SHA-256 artifact digest.' \
    "WARNING: reviewed Docker installer URL: ${DOCKER_INSTALLER_URL}" \
    "WARNING: reviewed Docker installer SHA-256: ${DOCKER_INSTALLER_SHA256,,}" >&2
if [[ -n "$INSTALL_CONFIRM_ARGUMENT" ]]; then
    [[ "$INSTALL_CONFIRM_ARGUMENT" == I_UNDERSTAND ]] ||
        die '--confirm must equal I_UNDERSTAND'
    echo 'INFO: installer confirmation accepted.' >&2
elif [[ -t 0 && -t 1 && -r /dev/tty ]]; then
    printf '%s' 'Type I_UNDERSTAND as confirmation: ' >&2
    read -r INSTALL_INTERACTIVE_CONFIRMATION </dev/tty
    [[ "$INSTALL_INTERACTIVE_CONFIRMATION" == I_UNDERSTAND ]] ||
        die 'installer confirmation did not match I_UNDERSTAND'
    echo 'INFO: installer confirmation accepted.' >&2
else
    die 'installer confirmation required: use --confirm I_UNDERSTAND'
fi

if [[ -n "$DOCKER_INSTALLER_SOURCE_CONFIRM" ]]; then
    [[ "$DOCKER_INSTALLER_SOURCE_CONFIRM" == I_REVIEWED_SOURCE ]] ||
        die '--source-confirm must equal I_REVIEWED_SOURCE'
    echo 'INFO: installer source confirmation accepted.' >&2
elif [[ -t 0 && -t 1 && -r /dev/tty ]]; then
    printf '%s' 'Type I_REVIEWED_SOURCE after reviewing the exact URL and digest: ' >&2
    read -r INSTALL_INTERACTIVE_SOURCE_CONFIRMATION </dev/tty
    [[ "$INSTALL_INTERACTIVE_SOURCE_CONFIRMATION" == I_REVIEWED_SOURCE ]] ||
        die 'installer source confirmation did not match I_REVIEWED_SOURCE'
    echo 'INFO: installer source confirmation accepted.' >&2
else
    die 'installer source confirmation required: use --source-confirm I_REVIEWED_SOURCE'
fi

if ! command -v curl >/dev/null 2>&1; then
    die 'curl is required; install it separately before this script'
fi
if ! command -v sha256sum >/dev/null 2>&1; then
    die 'sha256sum is required'
fi

TMP_DIR="$(mktemp -d)"
cleanup() {
    local primary_status=$? cleanup_status=0 cleanup_failed=false
    trap - EXIT
    if rm -rf -- "$TMP_DIR"; then
        :
    else
        cleanup_status=$?
        cleanup_failed=true
        echo "ERROR: temporary-directory cleanup command failed (exit ${cleanup_status}): ${TMP_DIR}" >&2
    fi
    if [[ -e "$TMP_DIR" || -L "$TMP_DIR" ]]; then
        cleanup_failed=true
        echo "ERROR: temporary directory remains after cleanup: ${TMP_DIR}" >&2
    fi
    if [[ "$cleanup_failed" == true && "$primary_status" -eq 0 ]]; then
        primary_status=1
    fi
    exit "$primary_status"
}
trap cleanup EXIT

download() {
    local url="$1"
    local output="$2"
    local effective_url effective_host expected_host
    effective_url="$(curl --disable --fail --silent --show-error --location \
        --max-redirs 5 --proto '=https' --proto-redir '=https' --tlsv1.2 \
        --output "$output" \
        --write-out '%{url_effective}' "$url")"
    reject_control_chars 'effective download URL' "$effective_url"
    [[ "$effective_url" == https://* ]] ||
        die "download did not finish on HTTPS: $effective_url"
    expected_host="${url#https://}"
    expected_host="${expected_host%%/*}"
    effective_host="${effective_url#https://}"
    effective_host="${effective_host%%/*}"
    effective_host="${effective_host%%\?*}"
    [[ "${effective_host,,}" == "${expected_host,,}" ]] ||
        die "download redirected to an unreviewed host: ${effective_host:-<empty>} (expected ${expected_host})"
}

verify_sha256() {
    local label="$1"
    local path="$2"
    local expected="$3"
    expected="${expected,,}"
    local manifest="${TMP_DIR}/${label//[^[:alnum:]]/_}.sha256"
    local actual
    printf '%s  %s\n' "$expected" "$path" >"$manifest"
    if ! sha256sum --check --status "$manifest"; then
        read -r actual _ < <(sha256sum "$path")
        die "$label SHA-256 mismatch (expected $expected, got $actual)"
    fi
    read -r actual _ < <(sha256sum "$path")
    [[ "$actual" == "$expected" ]]
}

download_verified() {
    local label="$1"
    local url="$2"
    local expected="$3"
    local output="$4"
    [[ "$expected" =~ ^[[:xdigit:]]{64}$ ]] ||
        die "$label digest must be a reviewed 64-hex value"
    download "$url" "$output"
    verify_sha256 "$label" "$output" "$expected"
}

if [[ "$EUID" -eq 0 ]]; then
    PRIVILEGE=()
else
    command -v sudo >/dev/null 2>&1 || die 'sudo is required when not running as root'
    PRIVILEGE=(sudo)
fi

## Docker's script is never streamed into a shell: download, verify, then execute.
DOCKER_INSTALLER="$TMP_DIR/get-docker.sh"
download_verified \
    'Docker installer' \
    "$DOCKER_INSTALLER_URL" \
    "$DOCKER_INSTALLER_SHA256" \
    "$DOCKER_INSTALLER"
chmod 500 "$DOCKER_INSTALLER"
run_privileged() {
    "${PRIVILEGE[@]}" "$@"
}
run_privileged /bin/sh "$DOCKER_INSTALLER"
run_privileged systemctl enable --now docker

if [[ "$INSTALL_SKIP_NVIDIA" == true || "$INSTALL_SKIP_NVIDIA" == TRUE ]]; then
    echo 'INFO: NVIDIA Container Toolkit setup skipped by explicit opt-out.'
else
    check_nvidia_gpu() {
        command -v lshw >/dev/null 2>&1 &&
            lshw -C display 2>/dev/null | grep -qi 'vendor.*nvidia' &&
            command -v nvidia-smi >/dev/null 2>&1 &&
            nvidia-smi -L >/dev/null 2>&1
    }

    if check_nvidia_gpu; then
        echo 'INFO: NVIDIA GPU detected.'
        if command -v nvidia-container-toolkit >/dev/null 2>&1 ||
            command -v nvidia-docker >/dev/null 2>&1; then
            echo 'INFO: NVIDIA container support is already installed.'
        else
            INSTALL_NVIDIA="${BLR_INSTALL_NVIDIA:-}"
            if [[ -z "$INSTALL_NVIDIA" && -t 0 && -t 1 && -r /dev/tty ]]; then
                printf '%s' 'Install NVIDIA Container Toolkit? [y/N]: ' >&2
                read -r INSTALL_NVIDIA </dev/tty
            fi
            case "$INSTALL_NVIDIA" in
                y | Y | yes | YES) ;;
                *) echo 'INFO: NVIDIA container support not installed.'; INSTALL_NVIDIA=false ;;
            esac
            if [[ "$INSTALL_NVIDIA" != false ]]; then
                NVIDIA_CONTAINER_TOOLKIT_VERSION="${NVIDIA_CONTAINER_TOOLKIT_VERSION:-}"
                [[ -n "$NVIDIA_CONTAINER_TOOLKIT_VERSION" ]] ||
                    die 'NVIDIA_CONTAINER_TOOLKIT_VERSION is required; set the reviewed exact version available in the NVIDIA repository'
                reject_control_chars \
                    NVIDIA_CONTAINER_TOOLKIT_VERSION \
                    "$NVIDIA_CONTAINER_TOOLKIT_VERSION"
                # Keep one conservative package-version grammar for both apt and RPM;
                # package-manager selectors, globs, and options are intentionally rejected.
                [[ "$NVIDIA_CONTAINER_TOOLKIT_VERSION" =~ ^[0-9][0-9A-Za-z.+:~_-]*$ ]] ||
                    die 'NVIDIA_CONTAINER_TOOLKIT_VERSION must start with a digit and use only letters, digits, ., +, :, ~, _, or -'
                NVIDIA_GPGKEY_SHA256="${NVIDIA_GPGKEY_SHA256:-}"
                NVIDIA_DEB_REPO_SHA256="${NVIDIA_DEB_REPO_SHA256:-}"
                NVIDIA_RPM_REPO_SHA256="${NVIDIA_RPM_REPO_SHA256:-}"
                NVIDIA_GPGKEY="$TMP_DIR/nvidia-container-toolkit.gpg"
                NVIDIA_DEB_REPO="$TMP_DIR/nvidia-container-toolkit.list"
                NVIDIA_RPM_REPO="$TMP_DIR/nvidia-container-toolkit.repo"
                download_verified \
                    'NVIDIA GPG key' \
                    'https://nvidia.github.io/libnvidia-container/gpgkey' \
                    "$NVIDIA_GPGKEY_SHA256" \
                    "$NVIDIA_GPGKEY"
                download_verified \
                    'NVIDIA Debian repository' \
                    'https://nvidia.github.io/libnvidia-container/stable/deb/nvidia-container-toolkit.list' \
                    "$NVIDIA_DEB_REPO_SHA256" \
                    "$NVIDIA_DEB_REPO"
                download_verified \
                    'NVIDIA RPM repository' \
                    'https://nvidia.github.io/libnvidia-container/stable/rpm/nvidia-container-toolkit.repo' \
                    "$NVIDIA_RPM_REPO_SHA256" \
                    "$NVIDIA_RPM_REPO"
                if command -v apt-get >/dev/null 2>&1; then
                    command -v gpg >/dev/null 2>&1 || die 'gpg is required for NVIDIA Debian repository setup'
                    NVIDIA_KEYRING=/usr/share/keyrings/nvidia-container-toolkit-keyring.gpg
                    run_privileged gpg --dearmor --yes --output "$NVIDIA_KEYRING" "$NVIDIA_GPGKEY"
                    sed "s#deb https://#deb [signed-by=$NVIDIA_KEYRING] https://#g" \
                        "$NVIDIA_DEB_REPO" |
                        run_privileged tee /etc/apt/sources.list.d/nvidia-container-toolkit.list >/dev/null
                    run_privileged apt-get update
                    run_privileged apt-get install -y \
                        "nvidia-container-toolkit=${NVIDIA_CONTAINER_TOOLKIT_VERSION}"
                else
                    command -v rpm >/dev/null 2>&1 || die 'rpm is required for NVIDIA RPM repository setup'
                    if command -v dnf >/dev/null 2>&1; then
                        NVIDIA_RPM_PACKAGE_MANAGER=dnf
                    elif command -v yum >/dev/null 2>&1; then
                        NVIDIA_RPM_PACKAGE_MANAGER=yum
                    else
                        die 'supported RPM package manager not found for NVIDIA Container Toolkit'
                    fi
                    NVIDIA_RPM_REPO_SECURE="$TMP_DIR/nvidia-container-toolkit.secure.repo"
                    NVIDIA_RPM_KEYRING=/etc/pki/rpm-gpg/nvidia-container-toolkit.gpg
                    NVIDIA_RPM_KEY_URI="file://${NVIDIA_RPM_KEYRING}"

                    ## NVIDIA's published RPM recipe currently disables package checks and
                    ## points gpgkey at a mutable HTTPS URL. Rewrite every repository
                    ## stanza to require both metadata and package signatures and to use
                    ## the digest-verified local key, then import that same key into RPM.
                    if ! awk '
                        /^[[:space:]]*(gpgcheck|repo_gpgcheck)[[:space:]]*=/ {
                            value = $0
                            sub(/^[^=]*=[[:space:]]*/, "", value)
                            gsub(/[[:space:]]/, "", value)
                            if (value != "0" && value != "1") {
                                invalid = 1
                            }
                        }
                        END { exit invalid }
                    ' "$NVIDIA_RPM_REPO"; then
                        die 'NVIDIA RPM repository has an invalid signature-check value'
                    fi
                    sed \
                        -e 's/^[[:space:]]*gpgcheck[[:space:]]*=.*/gpgcheck=1/' \
                        -e 's/^[[:space:]]*repo_gpgcheck[[:space:]]*=.*/repo_gpgcheck=1/' \
                        -e "s#^[[:space:]]*gpgkey[[:space:]]*=.*#gpgkey=${NVIDIA_RPM_KEY_URI}#" \
                        "$NVIDIA_RPM_REPO" >"$NVIDIA_RPM_REPO_SECURE"
                    NVIDIA_RPM_STANZAS="$(grep -Ec '^\[[^]]+\]$' "$NVIDIA_RPM_REPO_SECURE" || true)"
                    [[ "$NVIDIA_RPM_STANZAS" =~ ^[1-9][0-9]*$ ]] ||
                        die 'NVIDIA RPM repository has no repository stanzas'
                    for field in gpgcheck repo_gpgcheck; do
                        NVIDIA_RPM_FIELD_COUNT="$(grep -Ec "^${field}=1$" "$NVIDIA_RPM_REPO_SECURE" || true)"
                        [[ "$NVIDIA_RPM_FIELD_COUNT" == "$NVIDIA_RPM_STANZAS" ]] ||
                            die "NVIDIA RPM repository does not require ${field}=1 in every stanza"
                    done
                    NVIDIA_RPM_KEY_COUNT="$(grep -Ec '^gpgkey=' "$NVIDIA_RPM_REPO_SECURE" || true)"
                    [[ "$NVIDIA_RPM_KEY_COUNT" == "$NVIDIA_RPM_STANZAS" ]] ||
                        die 'NVIDIA RPM repository does not pin a local gpgkey in every stanza'
                    if grep -E '^gpgkey=' "$NVIDIA_RPM_REPO_SECURE" |
                        grep -Fvxq "gpgkey=${NVIDIA_RPM_KEY_URI}"; then
                        die 'NVIDIA RPM repository contains an unpinned gpgkey'
                    fi
                    if ! awk -v key_uri="$NVIDIA_RPM_KEY_URI" '
                        function finish_stanza() {
                            if (gpg_count != 1 || repo_gpg_count != 1 || key_count != 1) {
                                invalid = 1
                            }
                        }
                        /^\[[^]]+\]$/ {
                            if (stanza_count > 0) {
                                finish_stanza()
                            }
                            stanza_count++
                            gpg_count = 0
                            repo_gpg_count = 0
                            key_count = 0
                            next
                        }
                        /^gpgcheck=1$/ { gpg_count++ }
                        /^repo_gpgcheck=1$/ { repo_gpg_count++ }
                        /^gpgkey=/ {
                            key_count++
                            if ($0 != "gpgkey=" key_uri) {
                                invalid = 1
                            }
                        }
                        END {
                            if (stanza_count == 0) {
                                invalid = 1
                            } else {
                                finish_stanza()
                            }
                            exit invalid
                        }
                    ' "$NVIDIA_RPM_REPO_SECURE"; then
                        die 'NVIDIA RPM repository has an invalid per-stanza signature policy'
                    fi
                    # Keep the verified key at the path retained by the repository file;
                    # importing only the temporary download would leave future package
                    # operations with a dangling gpgkey URI after cleanup.
                    run_privileged install -d -m 0755 /etc/pki/rpm-gpg
                    run_privileged install -m 0644 "$NVIDIA_GPGKEY" "$NVIDIA_RPM_KEYRING"
                    run_privileged rpm --import "$NVIDIA_RPM_KEYRING"
                    run_privileged install -d -m 0755 /etc/yum.repos.d
                    run_privileged install -m 0644 "$NVIDIA_RPM_REPO_SECURE" \
                        /etc/yum.repos.d/nvidia-container-toolkit.repo
                    run_privileged "$NVIDIA_RPM_PACKAGE_MANAGER" install -y \
                        "nvidia-container-toolkit-${NVIDIA_CONTAINER_TOOLKIT_VERSION}"
                fi
                run_privileged systemctl restart docker
            fi
        fi
    else
        echo 'INFO: no working NVIDIA GPU detected; NVIDIA setup skipped.'
    fi
fi

if [[ "$INSTALL_SKIP_DOCKER_GROUP" == true || "$INSTALL_SKIP_DOCKER_GROUP" == TRUE ]]; then
    echo 'INFO: docker-group modification skipped by explicit opt-out.'
elif [[ "$EUID" -eq 0 ]]; then
    echo 'INFO: running as root; docker-group modification is not needed.'
else
    CURRENT_USER="$(id -un)"
    if id -nG -- "$CURRENT_USER" 2>/dev/null | tr ' ' '\n' | grep -Fxq docker; then
        echo "INFO: ${CURRENT_USER} is already in the docker group."
    else
        ADD_USER_TO_DOCKER="${BLR_INSTALL_DOCKER_GROUP:-}"
        if [[ -z "$ADD_USER_TO_DOCKER" && -t 0 && -t 1 && -r /dev/tty ]]; then
            printf '%s' "Add ${CURRENT_USER} to the docker group? [y/N]: " >&2
            read -r ADD_USER_TO_DOCKER </dev/tty
        fi
        case "$ADD_USER_TO_DOCKER" in
            y | Y | yes | YES)
                run_privileged groupadd -f docker
                run_privileged usermod -aG docker "$CURRENT_USER"
                echo "INFO: ${CURRENT_USER} was added to the docker group; start a new login session."
                ;;
            *) echo 'INFO: docker-group modification skipped.' ;;
        esac
    fi
fi
