#!/usr/bin/env bash
#
# Regression probe: the Docker/devcontainer wrapper scripts must preserve
# caller argument boundaries.
#
# Every wrapper assembles its final command as a properly quoted bash array and, under
# BLR_WRAPPER_DRY_RUN=true, prints that argv ONE ELEMENT PER LINE instead of executing
# it (no Docker daemon, image, network, or `code` binary is required — dry-run never
# contacts a registry). This probe pushes an argument containing whitespace, a glob
# pattern, and a quote character through each wrapper's caller-argument path and
# asserts it arrives as exactly one argv element:
#   - unsplit   (the internal spaces survive inside a single element),
#   - unglobbed (a file matching the pattern exists in the CWD to arm the glob),
#   - verbatim  (byte-for-byte equality on the whole element).
#
# Wired into the host contract by crates/blr/tests/tooling_contract.rs; also runnable
# directly from any CWD: bash scripts/check_wrapper_args.sh
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

for wrapper in .docker/build.bash .docker/run.bash .docker/dev.bash .docker/join.bash \
    .devcontainer/open.bash; do
    if [[ ! -f "${REPO_ROOT}/${wrapper}" ]]; then
        echo "ERROR: ${wrapper} not found — run this probe from a full repository checkout." >&2
        exit 1
    fi
done

# Tricky argument: single + double spaces, an armed glob, and a quote character.
TRICKY='a b  *.probe "q"'

# Run from a scratch CWD holding a file the glob WOULD match if any wrapper re-globbed.
WORKDIR="$(mktemp -d)"
trap 'rm -rf "${WORKDIR}"' EXIT
touch "${WORKDIR}/armed.probe"
VOLUME_HOST_DIR="${WORKDIR}/probe host dir"
mkdir -p "${VOLUME_HOST_DIR}"
touch "${VOLUME_HOST_DIR}/${TRICKY}"
cd "${WORKDIR}"

CHECKS=0
FAILURES=0

fail() {
    echo "FAIL($1): $2"
    printf '%s\n' "----- wrapper output -----" "$3" "--------------------------"
    FAILURES=$((FAILURES + 1))
}

# probe <label> <expected-exact-argv-line> <wrapper> [args...]
probe() {
    local label="$1" expect="$2"
    shift 2
    CHECKS=$((CHECKS + 1))
    local out
    if ! out="$(BLR_WRAPPER_DRY_RUN=true "$@" 2>&1)"; then
        fail "${label}" "wrapper exited non-zero under BLR_WRAPPER_DRY_RUN=true" "${out}"
        return 0
    fi
    local hits
    hits="$(grep -Fxc -- "${expect}" <<<"${out}" || true)"
    if [[ "${hits}" != 1 ]]; then
        fail "${label}" "expected exactly one argv line equal to <${expect}>, got ${hits}" "${out}"
        return 0
    fi
    if grep -Fxq -- "armed.probe" <<<"${out}"; then
        fail "${label}" "glob was expanded (argv contains armed.probe)" "${out}"
        return 0
    fi
    if grep -Fxq -- "a" <<<"${out}" || grep -Fxq -- "b" <<<"${out}"; then
        fail "${label}" "argument was word-split (fragment appears as its own argv line)" "${out}"
        return 0
    fi
    echo "ok: ${label}"
}

## build.bash — forwarded build arguments, with and without a leading TAG
probe "build.bash TAG+args" "PROBE=${TRICKY}" \
    "${REPO_ROOT}/.docker/build.bash" some-tag --build-arg "PROBE=${TRICKY}"
probe "build.bash args" "PROBE=${TRICKY}" \
    "${REPO_ROOT}/.docker/build.bash" --build-arg "PROBE=${TRICKY}"

## run.bash — container CMD tail, -v volume value, -e environment value
probe "run.bash CMD" "${TRICKY}" "${REPO_ROOT}/.docker/run.bash" echo "${TRICKY}"
probe "run.bash -v" "${VOLUME_HOST_DIR}/${TRICKY}:/x:ro" \
    env BLR_TRUSTED_LOCAL=true \
    "${REPO_ROOT}/.docker/run.bash" --trusted-local-confirm I_UNDERSTAND \
    -v "${VOLUME_HOST_DIR}/${TRICKY}:/x:ro" echo ok
probe "run.bash -e" "PROBE=${TRICKY}" \
    env BLR_TRUSTED_LOCAL=true \
    "${REPO_ROOT}/.docker/run.bash" --trusted-local-confirm I_UNDERSTAND \
    -e "PROBE=${TRICKY}" echo ok
probe "run.bash noninteractive CMD" "${TRICKY}" \
    env BLR_CONTAINER_INTERACTIVE=false \
    "${REPO_ROOT}/.docker/run.bash" echo "${TRICKY}"

for interactive_mode in default true false; do
    CHECKS=$((CHECKS + 1))
    if [[ "$interactive_mode" == default ]]; then
        out="$(env -u BLR_CONTAINER_INTERACTIVE BLR_WRAPPER_DRY_RUN=true "$REPO_ROOT/.docker/run.bash" echo ok 2>&1)"
    else
        out="$(BLR_CONTAINER_INTERACTIVE="$interactive_mode" BLR_WRAPPER_DRY_RUN=true "$REPO_ROOT/.docker/run.bash" echo ok 2>&1)"
    fi
    for flag in --interactive --tty; do
        if grep -Fxq -- "$flag" <<<"$out"; then
            [[ "$interactive_mode" != false ]] || fail "noninteractive argv" "$flag must be absent" "$out"
        else
            [[ "$interactive_mode" == false ]] || fail "interactive argv" "$flag must remain enabled by default" "$out"
        fi
    done
    for flag in --rm --cap-drop --security-opt --user --network --ipc; do
        grep -Fxq -- "$flag" <<<"$out" || fail "interactive mode guards" "$flag is missing" "$out"
    done
done

## dev.bash — passes through run.bash (development-volume path)
probe "dev.bash CMD" "${TRICKY}" \
    env BLR_TRUSTED_LOCAL=true \
    "${REPO_ROOT}/.docker/dev.bash" --trusted-local-confirm I_UNDERSTAND \
    echo "${TRICKY}"

## join.bash — CMD, with and without a container-name suffix
probe "join.bash CMD" "${TRICKY}" "${REPO_ROOT}/.docker/join.bash" echo "${TRICKY}"
probe "join.bash suffix+CMD" "${TRICKY}" "${REPO_ROOT}/.docker/join.bash" 2 echo "${TRICKY}"
probe "join.bash suffix name" "$(basename "${REPO_ROOT}")2" \
    "${REPO_ROOT}/.docker/join.bash" 2 echo "${TRICKY}"

## open.bash — workspace-folder argument
probe "open.bash folder" "${TRICKY}" "${REPO_ROOT}/.devcontainer/open.bash" "${TRICKY}"

## run.bash — explicit GPU opt-out must yield an argv without any GPU flags
CHECKS=$((CHECKS + 1))
out="$(BLR_WRAPPER_DRY_RUN=true ENABLE_GPU=false "${REPO_ROOT}/.docker/run.bash" echo ok 2>&1)"
if grep -Eq -- '^--gpus(=|$)|^--runtime$|^--device=|^--group-add$' <<<"${out}"; then
    fail "run.bash ENABLE_GPU=false" "GPU flags present despite the explicit opt-out" "${out}"
else
    echo "ok: run.bash ENABLE_GPU=false (argv has no GPU flags)"
fi

if [[ "${FAILURES}" -gt 0 ]]; then
    echo "wrapper argument-path probe: ${FAILURES}/${CHECKS} check(s) FAILED"
    exit 1
fi
echo "wrapper argument-path probe: all ${CHECKS} checks passed"

# expect_fail <label> <command...>
# Security-sensitive options must fail closed before Docker is invoked. Keep this helper
# array-based: the hostile values below are data, never shell source.
expect_fail() {
    local label="$1"
    shift
    CHECKS=$((CHECKS + 1))
    local out
    if out="$("$@" 2>&1)"; then
        fail "$label" "expected command to fail closed" "$out"
    else
        echo "ok: $label"
    fi
}

## Security negatives: hostile values and privileged paths must not silently reach Docker.
PWN_MARKER="$WORKDIR/pwned"
HOSTILE_SUBCOMMAND='$'"(touch $PWN_MARKER)"
HOSTILE_IMAGE='bad image;touch '"$PWN_MARKER"
HOSTILE_NAME='bad name;touch '"$PWN_MARKER"
expect_fail "run.bash rejects unconfirmed trusted-local mode" \
    env BLR_WRAPPER_DRY_RUN=true BLR_TRUSTED_LOCAL=true ENABLE_HOST_NETWORK=true \
    "$REPO_ROOT/.docker/run.bash" echo ok
expect_fail "run.bash rejects privileged option without trusted-local mode" \
    env BLR_WRAPPER_DRY_RUN=true DOCKER_RUN_OPTS='--privileged' \
    "$REPO_ROOT/.docker/run.bash" echo ok
expect_fail "run.bash rejects invalid ENABLE_GPU value" \
    env BLR_WRAPPER_DRY_RUN=true ENABLE_GPU=perhaps \
    "$REPO_ROOT/.docker/run.bash" echo ok
expect_fail "run.bash rejects invalid interactive mode" \
    env BLR_WRAPPER_DRY_RUN=true BLR_CONTAINER_INTERACTIVE=perhaps \
    "$REPO_ROOT/.docker/run.bash" echo ok
expect_fail "noninteractive mode still rejects untrusted binds" \
    env BLR_WRAPPER_DRY_RUN=true BLR_CONTAINER_INTERACTIVE=false BLR_TRUSTED_LOCAL=false \
    "$REPO_ROOT/.docker/run.bash" -v "$WORKDIR:/probe:ro" echo ok
expect_fail "run.bash rejects hostile image reference" \
    env BLR_WRAPPER_DRY_RUN=true IMAGE_NAME="$HOSTILE_IMAGE" \
    "$REPO_ROOT/.docker/run.bash" echo ok
expect_fail "run.bash rejects hostile container name" \
    env BLR_WRAPPER_DRY_RUN=true CONTAINER_NAME="$HOSTILE_NAME" \
    "$REPO_ROOT/.docker/run.bash" echo ok
expect_fail "run.bash rejects sensitive host mount without trusted-local mode" \
    env BLR_WRAPPER_DRY_RUN=true \
    "$REPO_ROOT/.docker/run.bash" -v /:/host echo ok
expect_fail "dev.bash rejects non-absolute container mount target" \
    env BLR_WRAPPER_DRY_RUN=true DEV_VOLUME_DOCKER_DIR="$HOSTILE_SUBCOMMAND" \
    "$REPO_ROOT/.docker/dev.bash" echo ok
if [[ -e "$PWN_MARKER" ]]; then
    fail "hostile environment value executed host shell code" "marker exists at $PWN_MARKER"
fi

## Join container-list failures and a successful empty list have distinct outcomes.
TOOL_FIXTURE_BIN="${WORKDIR}/tool-bin"
mkdir -p -- "$TOOL_FIXTURE_BIN"
cat > "${TOOL_FIXTURE_BIN}/id" <<'EOF'
#!/usr/bin/env bash
case "${1:-}" in
    -nG) printf 'fixture docker\n' ;;
    -un) printf 'fixture-user\n' ;;
    *) exit 95 ;;
esac
EOF
cat > "${TOOL_FIXTURE_BIN}/docker" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
[[ "${1:-}" == container && "${2:-}" == list ]] || exit 96
case "${JOIN_DOCKER_MODE:-list}" in
    list) printf '%s\n' "${JOIN_DOCKER_LIST:-}" ;;
    *) printf 'fixture docker list failed\n' >&2 ;;
esac
exit "${JOIN_DOCKER_STATUS:-0}"
EOF
chmod +x -- "${TOOL_FIXTURE_BIN}/id" "${TOOL_FIXTURE_BIN}/docker"

run_join_list_case() {
    local label="$1" mode="$2" list="$3" docker_status="$4" expected_status="$5"
    local stdout_file="${WORKDIR}/join-${label}.stdout"
    local stderr_file="${WORKDIR}/join-${label}.stderr" status=0
    CHECKS=$((CHECKS + 1))
    if env PATH="${TOOL_FIXTURE_BIN}:${PATH}" JOIN_DOCKER_MODE="$mode" \
        JOIN_DOCKER_LIST="$list" JOIN_DOCKER_STATUS="$docker_status" \
        "$REPO_ROOT/.docker/join.bash" echo fixture >"$stdout_file" 2>"$stderr_file"; then
        status=0
    else
        status=$?
    fi
    if [[ "$status" -ne "$expected_status" ]]; then
        fail "join.bash list ${label}" "expected exit ${expected_status}, got ${status}" \
            "$(cat "$stderr_file")"
    fi
    if [[ "$mode" == fail ]]; then
        grep -Fq 'Docker container list failed' "$stderr_file" ||
            fail "join.bash list ${label}" "missing Docker-list failure diagnostic" \
                "$(cat "$stderr_file")"
        if grep -Fq 'There are no active containers' "$stderr_file"; then
            fail "join.bash list ${label}" "reported a failed query as an empty list" \
                "$(cat "$stderr_file")"
        fi
    else
        grep -Fq 'There are no active containers' "$stderr_file" ||
            fail "join.bash list ${label}" "successful empty list diagnostic missing" \
                "$(cat "$stderr_file")"
        if grep -Fq 'Docker container list failed' "$stderr_file"; then
            fail "join.bash list ${label}" "successful empty list reported query failure" \
                "$(cat "$stderr_file")"
        fi
    fi
    [[ ! -s "$stdout_file" ]] ||
        fail "join.bash list ${label}" "Docker exec ran despite no selected container" \
            "$(cat "$stdout_file")"
}

run_join_list_case failed-query fail '' 37 37
run_join_list_case empty-list list '' 0 1

## Installer cleanup runs against a temporary fixture root and mocked external commands.
INSTALL_FIXTURE_ROOT="${WORKDIR}/installer-fixture"
INSTALL_FIXTURE_BIN="${INSTALL_FIXTURE_ROOT}/bin"
INSTALL_FIXTURE_TMP="${INSTALL_FIXTURE_ROOT}/owned-tmp"
INSTALL_FIXTURE_PAYLOAD="${INSTALL_FIXTURE_ROOT}/get-docker.sh"
mkdir -p -- "$INSTALL_FIXTURE_BIN"
cat >"$INSTALL_FIXTURE_PAYLOAD" <<'EOF'
#!/bin/sh
exit 0
EOF
cat >"${INSTALL_FIXTURE_BIN}/mktemp" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
[[ "${1:-}" == -d && "$#" == 1 ]] || exit 97
/bin/mkdir -- "$INSTALL_FIXTURE_TMP"
printf '%s\n' "$INSTALL_FIXTURE_TMP"
EOF
cat >"${INSTALL_FIXTURE_BIN}/curl" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
output=''
while (($# > 0)); do
    if [[ "$1" == --output ]]; then
        output="$2"
        shift 2
    else
        shift
    fi
done
[[ -n "$output" ]] || exit 98
/bin/cat -- "$INSTALL_FIXTURE_PAYLOAD" >"$output"
printf '%s' 'https://get.docker.com'
EOF
cat >"${INSTALL_FIXTURE_BIN}/systemctl" <<'EOF'
#!/usr/bin/env bash
exit "${INSTALL_SYSTEMCTL_STATUS:-0}"
EOF
cat >"${INSTALL_FIXTURE_BIN}/rm" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
requested="${!#}"
if [[ "$requested" == "$INSTALL_FIXTURE_TMP" ]]; then
    case "${INSTALL_RM_MODE:-real}" in
        fail) printf 'fixture installer rm failed\n' >&2; exit 48 ;;
        noop) exit 0 ;;
        real) ;;
        *) exit 99 ;;
    esac
fi
exec /bin/rm "$@"
EOF
cat >"${INSTALL_FIXTURE_BIN}/sudo" <<'EOF'
#!/usr/bin/env bash
exec "$@"
EOF
chmod +x -- "${INSTALL_FIXTURE_BIN}"/*
INSTALL_FIXTURE_DIGEST="$(sha256sum "$INSTALL_FIXTURE_PAYLOAD" | cut -d ' ' -f 1)"

run_installer_cleanup_case() {
    local label="$1" rm_mode="$2" systemctl_status="$3" expected_status="$4"
    local stderr_file="${WORKDIR}/installer-${label}.stderr" status=0
    /bin/rm -rf -- "$INSTALL_FIXTURE_TMP"
    CHECKS=$((CHECKS + 1))
    if env PATH="${INSTALL_FIXTURE_BIN}:${PATH}" \
        INSTALL_FIXTURE_TMP="$INSTALL_FIXTURE_TMP" \
        INSTALL_FIXTURE_PAYLOAD="$INSTALL_FIXTURE_PAYLOAD" \
        INSTALL_RM_MODE="$rm_mode" INSTALL_SYSTEMCTL_STATUS="$systemctl_status" \
        BLR_INSTALL_SKIP_NVIDIA=true BLR_INSTALL_SKIP_DOCKER_GROUP=true \
        DOCKER_INSTALLER_SHA256="$INSTALL_FIXTURE_DIGEST" \
        "$REPO_ROOT/.docker/host/install_docker.bash" \
        --confirm I_UNDERSTAND --source-confirm I_REVIEWED_SOURCE \
        >/dev/null 2>"$stderr_file"; then
        status=0
    else
        status=$?
    fi
    if [[ "$status" -ne "$expected_status" ]]; then
        fail "installer cleanup ${label}" "expected exit ${expected_status}, got ${status}" \
            "$(cat "$stderr_file")"
    fi
    if [[ "$rm_mode" == real ]]; then
        [[ ! -e "$INSTALL_FIXTURE_TMP" && ! -L "$INSTALL_FIXTURE_TMP" ]] ||
            fail "installer cleanup ${label}" "owned temporary directory survived" \
                "$(cat "$stderr_file")"
    else
        grep -Fq "temporary directory remains after cleanup: ${INSTALL_FIXTURE_TMP}" \
            "$stderr_file" || fail "installer cleanup ${label}" \
            "missing cleanup survivor diagnostic" "$(cat "$stderr_file")"
        [[ -d "$INSTALL_FIXTURE_TMP" ]] ||
            fail "installer cleanup ${label}" "fixture did not retain temporary directory" \
                "$(cat "$stderr_file")"
        /bin/rm -rf -- "$INSTALL_FIXTURE_TMP"
    fi
}

run_installer_cleanup_case success real 0 0
run_installer_cleanup_case cleanup-command-failure fail 0 1
run_installer_cleanup_case no-op-success noop 0 1
run_installer_cleanup_case failed-primary-no-op noop 31 31

## GUI cleanup failures use only fixture xauth, Docker, rm, realpath, and sudo commands. The private
## auth file starts empty, and the xauth stub never writes authorization data. run.bash prefixes
## Docker with sudo when the caller is not in the docker group; the stub keeps that path on fixture
## Docker. Headless hosts may have no /tmp/.X11-unix, so the realpath stub resolves only that
## missing path; fixture Docker never mounts it.
GUI_FIXTURE_BIN="${WORKDIR}/gui-bin"
GUI_FIXTURE_TMP="${WORKDIR}/gui-tmp"
GUI_AUTH_PATH_FILE="${WORKDIR}/gui-auth-path"
GUI_DOCKER_ARGS_FILE="${WORKDIR}/gui-docker-args"
GUI_REAL_REALPATH="$(command -v realpath)"
mkdir -p -- "$GUI_FIXTURE_BIN" "$GUI_FIXTURE_TMP"
cat > "${GUI_FIXTURE_BIN}/xauth" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
case "${1:-}" in
    nlist)
        printf '0100 0000 00 00 00 00 00 00 00 00 00 00 00 00 00 00\n'
        ;;
    -f)
        [[ "${3:-}" == nmerge && "${4:-}" == - ]] || exit 91
        cat >/dev/null
        ;;
    *) exit 92 ;;
esac
EOF
cat > "${GUI_FIXTURE_BIN}/docker" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
case "${1:-}" in
    container | images)
        ;;
    run)
        printf '%s\n' "$@" > "$GUI_DOCKER_ARGS_FILE"
        exit "${GUI_DOCKER_STATUS:-0}"
        ;;
    *) exit 93 ;;
esac
EOF
cat > "${GUI_FIXTURE_BIN}/rm" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
requested="${!#}"
if [[ "$requested" == "$GUI_FIXTURE_TMP"/blr-xauth.* ]]; then
    printf '%s\n' "$requested" > "$GUI_AUTH_PATH_FILE"
    case "${GUI_RM_MODE:-real}" in
        fail)
            printf 'fixture rm failed for %s\n' "$requested" >&2
            exit 47
            ;;
        noop)
            exit 0
            ;;
        real) ;;
        *) exit 94 ;;
    esac
fi
exec /bin/rm "$@"
EOF
cat > "${GUI_FIXTURE_BIN}/realpath" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
if [[ "${!#}" == /tmp/.X11-unix && ! -e /tmp/.X11-unix ]]; then
    printf '%s\n' /tmp/.X11-unix
    exit 0
fi
exec "$GUI_REAL_REALPATH" "$@"
EOF
cat > "${GUI_FIXTURE_BIN}/sudo" <<'EOF'
#!/usr/bin/env bash
exec "$@"
EOF
chmod +x -- "${GUI_FIXTURE_BIN}/xauth" "${GUI_FIXTURE_BIN}/docker" "${GUI_FIXTURE_BIN}/rm" \
    "${GUI_FIXTURE_BIN}/realpath" "${GUI_FIXTURE_BIN}/sudo"

run_gui_cleanup_case() {
    local label="$1" rm_mode="$2" docker_status="$3" expected_status="$4"
    local stderr_file="${WORKDIR}/gui-${label}.stderr" status=0 auth_path
    CHECKS=$((CHECKS + 1))
    if env \
        BLR_TRUSTED_LOCAL=true \
        BLR_WRAPPER_DRY_RUN=false \
        ENABLE_GUI=true \
        DISPLAY=:fixture \
        TMPDIR="$GUI_FIXTURE_TMP" \
        GUI_AUTH_PATH_FILE="$GUI_AUTH_PATH_FILE" \
        GUI_FIXTURE_TMP="$GUI_FIXTURE_TMP" \
        GUI_DOCKER_ARGS_FILE="$GUI_DOCKER_ARGS_FILE" \
        GUI_RM_MODE="$rm_mode" \
        GUI_DOCKER_STATUS="$docker_status" \
        GUI_REAL_REALPATH="$GUI_REAL_REALPATH" \
        PATH="${GUI_FIXTURE_BIN}:${PATH}" \
        "$REPO_ROOT/.docker/run.bash" --trusted-local-confirm I_UNDERSTAND echo fixture \
        >/dev/null 2>"$stderr_file"; then
        status=0
    else
        status=$?
    fi
    if [[ "$status" -ne "$expected_status" ]]; then
        fail "run.bash GUI cleanup ${label}" "expected exit ${expected_status}, got ${status}" \
            "$(cat "$stderr_file")"
    fi
    auth_path=$(cat "$GUI_AUTH_PATH_FILE")
    [[ "$auth_path" == "$GUI_FIXTURE_TMP"/blr-xauth.* ]] ||
        fail "run.bash GUI cleanup ${label}" "unexpected owned auth path ${auth_path}" ""
    [[ ! -s "$auth_path" ]] ||
        fail "run.bash GUI cleanup ${label}" "fixture auth file contains data" ""
    if [[ "$rm_mode" == fail ]]; then
        grep -Fq "fixture rm failed for ${auth_path}" "$stderr_file" ||
            fail "run.bash GUI cleanup ${label}" "missing rm failure diagnostic" "$(cat "$stderr_file")"
        [[ -e "$auth_path" || -L "$auth_path" ]] ||
            fail "run.bash GUI cleanup ${label}" "fixture rm did not leave the owned path" ""
    elif [[ "$rm_mode" == noop ]]; then
        grep -Fq "remains after cleanup: ${auth_path}" "$stderr_file" ||
            fail "run.bash GUI cleanup ${label}" "missing survivor diagnostic" "$(cat "$stderr_file")"
        [[ -e "$auth_path" || -L "$auth_path" ]] ||
            fail "run.bash GUI cleanup ${label}" "fixture rm did not leave the owned path" ""
    else
        [[ ! -e "$auth_path" && ! -L "$auth_path" ]] ||
            fail "run.bash GUI cleanup ${label}" "owned auth path survived cleanup" ""
    fi
    /bin/rm -f -- "$auth_path"
    [[ ! -e "$auth_path" && ! -L "$auth_path" ]] ||
        fail "run.bash GUI cleanup ${label}" "fixture auth path cleanup failed" ""
}

run_gui_cleanup_case success real 0 0
run_gui_cleanup_case cleanup-failure fail 0 47
run_gui_cleanup_case primary-failure fail 31 31
run_gui_cleanup_case no-op noop 0 1

if [[ "$FAILURES" -gt 0 ]]; then
    echo "wrapper security probe: $FAILURES/$CHECKS check(s) FAILED"
    exit 1
fi
echo "wrapper security probe: all $CHECKS checks passed"
