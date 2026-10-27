#!/usr/bin/env bash
# This probe is intentionally offline: wrapper checks use dry-run argv output, installer checks use
# a deliberately bad digest and fake downloader, and Docker context checks use a synthetic
# adversarial inventory.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" &>/dev/null && pwd)"
REPOSITORY_DIR="$(dirname "${SCRIPT_DIR}")"

fail() {
    echo "FAIL: $*" >&2
    exit 1
}

require_file() {
    [[ -f "$1" ]] || fail "missing required file: $1"
}

require_text() {
    local file="$1"
    local text="$2"
    grep -Fq -- "$text" "$file" || fail "${file}: missing ${text@Q}"
}

for wrapper in \
    "${REPOSITORY_DIR}/.docker/build.bash" \
    "${REPOSITORY_DIR}/.docker/join.bash" \
    "${REPOSITORY_DIR}/.docker/run.bash" \
    "${REPOSITORY_DIR}/.docker/dev.bash" \
    "${REPOSITORY_DIR}/.docker/host/install_docker.bash"; do
    require_file "${wrapper}"
    bash -n "${wrapper}"
    require_text "${wrapper}" "set -euo pipefail"
done
require_file "${REPOSITORY_DIR}/.devcontainer/devcontainer.json"
require_file "${REPOSITORY_DIR}/.dockerignore"

## Wrapper default: no host namespace, GPU, display, input, or broad capability access.
safe_argv="$(
    BLR_WRAPPER_DRY_RUN=true \
    ENABLE_GPU=false \
    DOCKERHUB_USER=andrejorsula \
    CONTAINER_NAME=blr-security-probe \
    "${REPOSITORY_DIR}/.docker/run.bash" echo ok 2>&1
)"
for forbidden in \
    "--privileged" \
    "--gpus" \
    "--device=" \
    "--group-add" \
    "/dev/dri" \
    "/dev/input" \
    "/tmp/.X11-unix"; do
    if grep -Fq -- "${forbidden}" <<<"${safe_argv}"; then
        fail "safe wrapper argv contains ${forbidden@Q}"
    fi
done
grep -Fq -- "--user" <<<"${safe_argv}" ||
    fail 'safe wrapper argv misses --user'

argv_pair_present() {
    local name="$1"
    local value="$2"
    local text="$3"
    awk -v name="$name" -v value="$value" \
        'previous == name && $0 == value { found = 1 } { previous = $0 } END { exit !found }' \
        <<<"$text"
}
for pair in \
    "--network bridge" \
    "--ipc private" \
    "--cap-drop ALL" \
    "--security-opt no-new-privileges:true"; do
    pair_name="${pair%% *}"
    pair_value="${pair#* }"
    argv_pair_present "$pair_name" "$pair_value" "${safe_argv}" ||
        fail "safe wrapper argv misses ${pair@Q}"
done
for pair in "--network host" "--ipc host"; do
    pair_name="${pair%% *}"
    pair_value="${pair#* }"
    if argv_pair_present "$pair_name" "$pair_value" "${safe_argv}"; then
        fail "safe wrapper argv contains $pair_name $pair_value"
    fi
done

## Trusted-local warning must precede confirmation, and host namespaces remain opt-in.
trusted_argv="$(
    BLR_WRAPPER_DRY_RUN=true \
    BLR_TRUSTED_LOCAL=true \
    ENABLE_HOST_NETWORK=true \
    ENABLE_HOST_IPC=true \
    ENABLE_GPU=false \
    DOCKERHUB_USER=andrejorsula \
    CONTAINER_NAME=blr-security-trusted \
    "${REPOSITORY_DIR}/.docker/run.bash" --trusted-local-confirm I_UNDERSTAND echo ok 2>&1
)"
argv_pair_present --network host "${trusted_argv}" ||
    fail "trusted-local network opt-in did not reach Docker argv"
argv_pair_present --ipc host "${trusted_argv}" ||
    fail "trusted-local IPC opt-in did not reach Docker argv"
warning_line="$(grep -nF 'WARNING' <<<"${trusted_argv}" | head -n1 | cut -d: -f1)"
confirm_line="$(grep -nF 'confirmation' <<<"${trusted_argv}" | head -n1 | cut -d: -f1)"
[[ -n "${warning_line}" && -n "${confirm_line}" && "${warning_line}" -lt "${confirm_line}" ]] ||
    fail "trusted-local warning/confirmation order is not explicit"

## Every caller-supplied host bind is a trusted-local capability, regardless of
## whether its spelling looks broad. The fixture also proves that policy sees the
## canonical target rather than a symlink alias.
fixture_dir="$(mktemp -d)"
trap 'rm -rf -- "${fixture_dir}"' EXIT
HOST_FIXTURE="${fixture_dir}/host"
mkdir -p "${HOST_FIXTURE}/ordinary" "${HOST_FIXTURE}/dev-source"
python3 - "${HOST_FIXTURE}/docker.sock" <<'PY'
import socket
import sys

listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
listener.bind(sys.argv[1])
listener.close()
PY
ln -s /etc/shadow "${HOST_FIXTURE}/shadow-link"
ln -s "${HOST_FIXTURE}/dev-source" "${HOST_FIXTURE}/dev-link"
expect_fail() {
    local label="$1"
    shift
    if "$@" >/dev/null 2>&1; then
        fail "${label} unexpectedly succeeded"
    fi
}

## A non-dry fake Docker boundary exercises join.bash's daemon path without touching
## the host daemon. The list deliberately includes near-miss names so matching must be
## fixed and exact rather than an unanchored regular expression.
join_bin="${fixture_dir}/join-bin"
mkdir -p "${join_bin}"
cat >"${join_bin}/docker" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
case "${1:-} ${2:-}" in
    'container list')
        printf '%s\n' "${BLR_SECURITY_JOIN_CONTAINERS:-blr}"
        ;;
    exec*)
        printf '%s\n' "$@" >"${BLR_SECURITY_JOIN_EXEC_MARKER}"
        ;;
    *)
        exit 64
        ;;
esac
EOF
cat >"${join_bin}/sudo" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
exec "$@"
EOF
chmod +x "${join_bin}/docker" "${join_bin}/sudo"
## join.bash derives the container name from the repository directory whenever a
## root Dockerfile is present (`CONTAINER_NAME="$(basename "${REPOSITORY_DIR}")"`),
## falling back to "blr" only when it is not. This fixture used to hardcode "blr"
## on both sides of that, so it asserted correctly only when the checkout
## directory happened to be named "blr" -- which is true of a developer clone and
## false of CI, where `actions/checkout` uses the repository name "sample_private".
## There every assertion below failed with
##   ERROR: There are no active containers with the name "sample_private".
## a fixture defect reported as a wrapper defect. Deriving the name the same way
## join.bash does keeps each assertion exactly as strict -- exact match, case
## sensitivity, near-miss rejection, suffix-prefix collision -- while making none
## of them depend on what the checkout is called.
join_container="$(basename "${REPOSITORY_DIR}")"
join_container_upper="$(printf '%s' "${join_container}" | tr '[:lower:]' '[:upper:]')"
if [[ "${join_container_upper}" == "${join_container}" ]]; then
    join_container_upper="$(printf '%s' "${join_container}" | tr '[:upper:]' '[:lower:]')"
fi

join_exec_marker="${fixture_dir}/join-exec.args"
join_run() {
    PATH="${join_bin}:${PATH}" \
        BLR_WRAPPER_DRY_RUN=false \
        BLR_SECURITY_JOIN_EXEC_MARKER="${join_exec_marker}" \
        BLR_SECURITY_JOIN_CONTAINERS="$1" \
        "${REPOSITORY_DIR}/.docker/join.bash" "${@:2}"
}
rm -f -- "${join_exec_marker}"
if ! join_run "${join_container}" echo ok >"${fixture_dir}/join-no-suffix.out" 2>"${fixture_dir}/join-no-suffix.err"; then
    fail "join.bash no-suffix non-dry invocation failed: $(<"${fixture_dir}/join-no-suffix.err")"
fi
grep -Fxq -- "${join_container}" "${join_exec_marker}" ||
    fail 'join.bash no-suffix invocation did not execute the exact base container'

rm -f -- "${join_exec_marker}"
expect_fail 'join.bash rejects case-mismatched active container' \
    join_run "${join_container_upper}" echo ok
[[ ! -e "${join_exec_marker}" ]] ||
    fail 'join.bash treated a case-mismatched container as the repository container'

rm -f -- "${join_exec_marker}"
if ! join_run "not${join_container}"$'\n'"${join_container}" echo ok >"${fixture_dir}/join-near-miss.out" 2>"${fixture_dir}/join-near-miss.err"; then
    fail "join.bash exact-name invocation failed: $(<"${fixture_dir}/join-near-miss.err")"
fi
grep -Fxq -- "${join_container}" "${join_exec_marker}" ||
    fail 'join.bash accepted no exact base container from a near-miss list'

rm -f -- "${join_exec_marker}"
expect_fail 'join.bash rejects a suffix prefix collision' join_run "${join_container}10" 1 echo ok
[[ ! -e "${join_exec_marker}" ]] ||
    fail 'join.bash executed a non-existent exact suffix after a prefix collision'

hostile_join_repo="${fixture_dir}/repo[probe]"
mkdir -p "${hostile_join_repo}/.docker"
cp "${REPOSITORY_DIR}/.docker/join.bash" "${hostile_join_repo}/.docker/join.bash"
: >"${hostile_join_repo}/Dockerfile"
hostile_join_err="${fixture_dir}/join-hostile.err"
if PATH="${join_bin}:${PATH}" BLR_WRAPPER_DRY_RUN=false \
    BLR_SECURITY_JOIN_EXEC_MARKER="${join_exec_marker}" \
    "${hostile_join_repo}/.docker/join.bash" echo ok \
    >"${fixture_dir}/join-hostile.out" 2>"${hostile_join_err}"; then
    fail 'join.bash accepted regex metacharacters in the repository container name'
fi
grep -Fq -- 'CONTAINER_NAME contains unsupported characters' "${hostile_join_err}" ||
    fail 'join.bash did not reject an invalid repository-derived container name'

expect_fail 'docker.sock bind without trusted-local confirmation' \
    env BLR_WRAPPER_DRY_RUN=true \
    "${REPOSITORY_DIR}/.docker/run.bash" \
    -v "${HOST_FIXTURE}/docker.sock:/var/run/docker.sock" echo ok
expect_fail '/etc/shadow bind without trusted-local confirmation' \
    env BLR_WRAPPER_DRY_RUN=true \
    "${REPOSITORY_DIR}/.docker/run.bash" \
    -v /etc/shadow:/host-shadow echo ok
expect_fail 'relative bind source' \
    env BLR_WRAPPER_DRY_RUN=true \
    "${REPOSITORY_DIR}/.docker/run.bash" \
    -v relative:/host echo ok
canonical_argv="$(
    env BLR_WRAPPER_DRY_RUN=true \
        BLR_TRUSTED_LOCAL=true \
        CONTAINER_NAME=blr-security-canonical \
        "${REPOSITORY_DIR}/.docker/run.bash" \
        --trusted-local-confirm I_UNDERSTAND \
        -v "${HOST_FIXTURE}/shadow-link:/shadow:ro" echo ok 2>&1
)"
grep -Fq -- '/etc/shadow:/shadow:ro' <<<"${canonical_argv}" ||
    fail 'trusted symlink bind was not canonicalized before Docker argv assembly'
if grep -Fq -- "${HOST_FIXTURE}/shadow-link:/shadow:ro" <<<"${canonical_argv}"; then
    fail 'Docker argv retained the symlink alias instead of its canonical source'
fi
expect_fail 'explicit root container UID' \
    env BLR_WRAPPER_DRY_RUN=true BLR_CONTAINER_UID=0 \
    "${REPOSITORY_DIR}/.docker/run.bash" echo ok
expect_fail 'custom Docker options cannot override container UID' \
    env BLR_WRAPPER_DRY_RUN=true \
        BLR_TRUSTED_LOCAL=true \
        BLR_TRUSTED_LOCAL_CONFIRM=I_UNDERSTAND \
        DOCKER_RUN_OPTS='--user 0' \
        "${REPOSITORY_DIR}/.docker/run.bash" echo ok

## Development mounts reject relative paths, lexical traversal, and symlink aliases
## before delegating the write-capable mount to run.bash.
expect_fail 'dev.bash relative source' \
    env BLR_WRAPPER_DRY_RUN=true DEV_VOLUME_HOST_DIR=relative \
    "${REPOSITORY_DIR}/.docker/dev.bash" echo ok
expect_fail 'dev.bash traversal source' \
    env BLR_WRAPPER_DRY_RUN=true DEV_VOLUME_HOST_DIR="${HOST_FIXTURE}/dev-source/../dev-source" \
    "${REPOSITORY_DIR}/.docker/dev.bash" echo ok
expect_fail 'dev.bash symlink source' \
    env BLR_WRAPPER_DRY_RUN=true DEV_VOLUME_HOST_DIR="${HOST_FIXTURE}/dev-link" \
    "${REPOSITORY_DIR}/.docker/dev.bash" echo ok
expect_fail 'dev.bash traversal target' \
    env BLR_WRAPPER_DRY_RUN=true DEV_VOLUME_DOCKER_DIR=/workspace/../etc \
    "${REPOSITORY_DIR}/.docker/dev.bash" echo ok
expect_fail 'dev.bash explicit root container UID' \
    env BLR_WRAPPER_DRY_RUN=true \
        BLR_CONTAINER_UID=0 \
        BLR_TRUSTED_LOCAL=true \
        BLR_TRUSTED_LOCAL_CONFIRM=I_UNDERSTAND \
        DEV_VOLUME_HOST_DIR="${HOST_FIXTURE}/dev-source" \
        "${REPOSITORY_DIR}/.docker/dev.bash" echo ok
dev_argv="$(
    env BLR_WRAPPER_DRY_RUN=true \
        BLR_TRUSTED_LOCAL=true \
        BLR_CONTAINER_UID=1001 \
        BLR_CONTAINER_GID=1001 \
        DEV_VOLUME_HOST_DIR="${HOST_FIXTURE}/dev-source" \
        CONTAINER_NAME=blr-security-dev \
        "${REPOSITORY_DIR}/.docker/dev.bash" --trusted-local-confirm I_UNDERSTAND echo ok 2>&1
)"
grep -Fq -- "${HOST_FIXTURE}/dev-source:/workspace:rw" <<<"${dev_argv}" ||
    fail 'validated dev source did not reach Docker as its canonical path'
argv_pair_present --user '1001:1001' "${dev_argv}" ||
    fail 'dev.bash did not preserve the host non-root UID/GID'
grep -Fq -- 'HOME=/workspace/.home' <<<"${dev_argv}" ||
    fail 'dev.bash did not provide a workspace-writable HOME'
grep -Fq -- 'CARGO_HOME=/workspace/.cargo' <<<"${dev_argv}" ||
    fail 'dev.bash did not provide a workspace-writable Cargo home'

expect_fail 'run.bash rejects inherited host environment values without trusted-local confirmation' \
    env BLR_WRAPPER_DRY_RUN=true \
        IMAGE_NAME=registry.example/blr@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa \
        SECRET_FROM_HOST=should-not-be-inherited \
        "${REPOSITORY_DIR}/.docker/run.bash" -e SECRET_FROM_HOST echo ok
trusted_env_argv="$(
    env BLR_WRAPPER_DRY_RUN=true \
        BLR_TRUSTED_LOCAL=true \
        IMAGE_NAME=registry.example/blr@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa \
        CONTAINER_NAME=blr-security-env \
        "${REPOSITORY_DIR}/.docker/run.bash" \
        --trusted-local-confirm I_UNDERSTAND \
        -e SECRET_FROM_HOST echo ok 2>&1
)"
grep -Fq -- 'SECRET_FROM_HOST' <<<"${trusted_env_argv}" ||
    fail 'trusted custom environment did not reach Docker argv'

expect_fail 'run.bash rejects an inherited trusted-local confirmation' \
    env BLR_WRAPPER_DRY_RUN=true \
        BLR_TRUSTED_LOCAL=true \
        BLR_TRUSTED_LOCAL_CONFIRM=I_UNDERSTAND \
        "${REPOSITORY_DIR}/.docker/run.bash" -v /etc/shadow:/shadow echo ok
expect_fail 'run.bash rejects repeated-slash target' \
    env BLR_WRAPPER_DRY_RUN=true \
        "${REPOSITORY_DIR}/.docker/run.bash" -v /etc/hosts://shadow echo ok
expect_fail 'run.bash rejects control character in target' \
    env BLR_WRAPPER_DRY_RUN=true \
        "${REPOSITORY_DIR}/.docker/run.bash" -v $'/etc/hosts:/shadow\n' echo ok

for user_opts in '-u root' '-uroot' '-u=0' '--user root' '--user=root' '--user=0'; do
    expect_fail "join.bash rejects user option ${user_opts@Q}" \
        env BLR_WRAPPER_DRY_RUN=true DOCKER_EXEC_OPTS="${user_opts}" \
        "${REPOSITORY_DIR}/.docker/join.bash" echo ok
done
expect_fail 'join.bash requires trusted-local confirmation for custom options' \
    env BLR_WRAPPER_DRY_RUN=true DOCKER_EXEC_OPTS='--workdir /workspace' \
    "${REPOSITORY_DIR}/.docker/join.bash" echo ok
join_argv="$(
    env BLR_WRAPPER_DRY_RUN=true \
        BLR_TRUSTED_LOCAL=true \
        DOCKER_EXEC_OPTS='--workdir /workspace' \
        "${REPOSITORY_DIR}/.docker/join.bash" \
        --trusted-local-confirm I_UNDERSTAND echo ok 2>&1
)"
grep -Fxq -- '--workdir' <<<"${join_argv}" ||
    fail 'trusted join option did not reach Docker argv'

## Build dry-run must not require a Docker daemon. A fake Docker binary that fails on
## every invocation proves the wrapper does not query `docker info` or other metadata.
mkdir -p "${fixture_dir}/no-docker-bin"
printf '%s\n' '#!/usr/bin/env bash' 'exit 91' >"${fixture_dir}/no-docker-bin/docker"
chmod +x "${fixture_dir}/no-docker-bin/docker"
if ! PATH="${fixture_dir}/no-docker-bin:${PATH}" \
    BLR_WRAPPER_DRY_RUN=true \
    "${REPOSITORY_DIR}/.docker/build.bash" probe --build-arg 'A=B' \
    >"${fixture_dir}/build-dry-run.out" 2>"${fixture_dir}/build-dry-run.err"; then
    fail 'build.bash dry-run queried a failing Docker binary'
fi

## The devcontainer must be strict JSON and must not carry host namespace/device/X11 wiring.
python3 - "${REPOSITORY_DIR}/.devcontainer/devcontainer.json" <<'PY'
import json
import sys

with open(sys.argv[1], encoding="utf-8") as stream:
    document = json.load(stream)
run_args = document.get("runArgs", [])
joined = "\n".join(run_args)
for forbidden in (
    "--privileged",
    "--network=host",
    "--ipc=host",
    "--gpus",
    "--runtime",
    "--device",
    "/dev/",
    ".X11-unix",
):
    if forbidden in joined:
        raise SystemExit(f"devcontainer carries forbidden default {forbidden!r}")
for required in (
    "--network=bridge",
    "--ipc=private",
    "--cap-drop=ALL",
    "--security-opt=no-new-privileges:true",
):
    if required not in joined:
        raise SystemExit(f"devcontainer misses safe default {required!r}")
if "initializeCommand" in document:
    raise SystemExit("devcontainer initializeCommand reintroduces host-shell interpolation")
if document.get("containerUser") != "blr" or document.get("remoteUser") != "blr":
    raise SystemExit("devcontainer must select the image's non-root blr account")
if any(argument.startswith("--user") for argument in run_args):
    raise SystemExit("devcontainer must use the image account instead of a fixed numeric user")
build_args = document.get("build", {}).get("args", {})
if build_args.get("BLR_UID") != "${localEnv:UID:1000}" or build_args.get("BLR_GID") != "${localEnv:GID:1000}":
    raise SystemExit("devcontainer must build the non-root account for the local UID/GID")
PY

## The final image must retain a writable non-root toolchain and workspace.  Keep
## this check text-based and offline; the pinned Docker supply-chain oracle covers
## the base/compiler/package identities separately.
dockerfile="${REPOSITORY_DIR}/Dockerfile"
require_file "${dockerfile}"
docker_text="$(<"${dockerfile}")"
for required in \
    'ENV CARGO_HOME="/opt/cargo"' \
    "PATH=\"/opt/cargo/bin:\${PATH}\"" \
    'ARG BLR_UID=1000' \
    'ARG BLR_GID=1000' \
    "groupadd --gid \"\${BLR_GID}\" blr" \
    "useradd --uid \"\${BLR_UID}\" --gid \"\${BLR_GID}\"" \
    'WORKDIR /workspace' \
    "COPY --chown=\${BLR_UID}:\${BLR_GID} Cargo.toml Cargo.lock README.md /workspace/" \
    "COPY --chown=\${BLR_UID}:\${BLR_GID} crates /workspace/crates" \
    "COPY --chown=\${BLR_UID}:\${BLR_GID} scripts/run_live_tests.sh scripts/collect_live_tests.sh scripts/live_quarantine.lib.sh scripts/live_runner.lib.sh scripts/live_quarantine.txt scripts/live_test_baseline.txt scripts/live_runner_fixture_test.sh scripts/perf_samples.py /workspace/scripts/" \
    "COPY --chown=\${BLR_UID}:\${BLR_GID} scripts/quarantine/mantaflow_fluid_crash.py /workspace/scripts/quarantine/" \
    "install -d -m 1775 -o root -g \"\${BLR_GID}\" /workspace" \
    "RUN printf '%s\\n' 'blr repository metadata excluded marker v1' > /workspace/.blr-repository-meta-excluded" \
    'chown root:root /workspace/.blr-repository-meta-excluded' \
    'chmod 0444 /workspace/.blr-repository-meta-excluded' \
    'USER blr'; do
    grep -Fq -- "${required}" <<<"${docker_text}" ||
        fail "Dockerfile misses non-root image contract ${required@Q}"
done
if grep -Fq -- '/root/.cargo/bin' <<<"${docker_text}"; then
    fail 'Dockerfile retains a root-only Cargo toolchain path'
fi
if grep -Fq -- 'BLR_REPOSITORY_META_EXCLUDED' <<<"${docker_text}"; then
    fail 'Dockerfile retains an ambient repository metadata skip environment marker'
fi
if grep -Eq '^[[:space:]]*COPY([[:space:]]+--[^[:space:]]+)*[[:space:]]+\.[[:space:]]' "${dockerfile}"; then
    fail 'Dockerfile must use an allowlisted COPY surface, not COPY .'
fi
copy_pattern="COPY --chown=\${BLR_UID}:\${BLR_GID} Cargo.toml Cargo.lock README.md /workspace/"
copy_line="$(grep -nF "$copy_pattern" "${dockerfile}" | cut -d: -f1)"
user_line="$(grep -nF 'USER blr' "${dockerfile}" | tail -n1 | cut -d: -f1)"
[[ -n "${copy_line}" && -n "${user_line}" && "${copy_line}" -lt "${user_line}" ]] ||
    fail 'Dockerfile selects its non-root user before copying the workspace'
last_user="$(grep -E '^[[:space:]]*USER[[:space:]]+' "${dockerfile}" | tail -n1)"
[[ "${last_user}" == 'USER blr' ]] ||
    fail "Dockerfile's final USER must be blr, got ${last_user@Q}"

## Downloaded installers must verify before execution. A wrong digest must not invoke sudo/sh.
installer="${REPOSITORY_DIR}/.docker/host/install_docker.bash"
require_text "${installer}" "sha256sum"
require_text "${installer}" "BLR_INSTALL_TRUSTED_SOURCE_CONFIRM"
require_text "${installer}" "https://get.docker.com"
require_text "${installer}" "rpm --import"
require_text "${installer}" "gpgcheck=1"
require_text "${installer}" "repo_gpgcheck=1"
require_text "${installer}" "nvidia-container-toolkit=\${NVIDIA_CONTAINER_TOOLKIT_VERSION}"
require_text "${installer}" "nvidia-container-toolkit-\${NVIDIA_CONTAINER_TOOLKIT_VERSION}"
if grep -nE '(^|[[:space:]])(curl|wget)[^#|]*\|([^|]|$)' "${installer}" >/dev/null; then
    fail "installer streams a downloader into another command"
fi
mkdir -p "${fixture_dir}/bin"
printf '%s\n' \
    '#!/usr/bin/env bash' \
    "printf \"%s\\\\n\" executed >\"\${BLR_SECURITY_EXEC_MARKER}\"" \
    'exit 0' >"${fixture_dir}/docker-install.sh"
cat >"${fixture_dir}/bin/curl" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
output=''
write_out=''
while (($#)); do
    case "$1" in
        --output) output="$2"; shift 2 ;;
        --write-out) write_out="$2"; shift 2 ;;
        *) shift ;;
    esac
done
[[ -n "${output}" ]]
cp "${BLR_SECURITY_INSTALL_FIXTURE}" "${output}"
if [[ -n "${write_out}" ]]; then
    printf '%s' "${BLR_SECURITY_EFFECTIVE_URL:-https://get.docker.com}"
fi
EOF
cat >"${fixture_dir}/bin/sudo" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' sudo-called >"${BLR_SECURITY_SUDO_MARKER}"
exec "$@"
EOF
chmod +x "${fixture_dir}/bin/curl" "${fixture_dir}/bin/sudo"
if PATH="${fixture_dir}/bin:${PATH}" \
    BLR_INSTALL_SKIP_NVIDIA=true \
    BLR_INSTALL_SKIP_DOCKER_GROUP=true \
    DOCKER_INSTALLER_URL=https://get.docker.com \
    DOCKER_INSTALLER_SHA256=0000000000000000000000000000000000000000000000000000000000000000 \
    BLR_SECURITY_INSTALL_FIXTURE="${fixture_dir}/docker-install.sh" \
    BLR_SECURITY_EXEC_MARKER="${fixture_dir}/installer-executed" \
    BLR_SECURITY_SUDO_MARKER="${fixture_dir}/sudo-called" \
    bash "${installer}" --confirm I_UNDERSTAND >"${fixture_dir}/missing-source.out" 2>"${fixture_dir}/missing-source.err"; then
    fail 'installer accepted an unconfirmed reviewed source'
fi
if PATH="${fixture_dir}/bin:${PATH}" \
    BLR_INSTALL_SKIP_NVIDIA=true \
    BLR_INSTALL_SKIP_DOCKER_GROUP=true \
    DOCKER_INSTALLER_URL=https://unreviewed.invalid/docker-install.sh \
    DOCKER_INSTALLER_SHA256=0000000000000000000000000000000000000000000000000000000000000000 \
    BLR_SECURITY_INSTALL_FIXTURE="${fixture_dir}/docker-install.sh" \
    BLR_SECURITY_EXEC_MARKER="${fixture_dir}/installer-executed" \
    BLR_SECURITY_SUDO_MARKER="${fixture_dir}/sudo-called" \
    bash "${installer}" --confirm I_UNDERSTAND --source-confirm I_REVIEWED_SOURCE >"${fixture_dir}/alternate-source.out" 2>"${fixture_dir}/alternate-source.err"; then
    fail 'installer accepted an alternate artifact source'
fi
if PATH="${fixture_dir}/bin:${PATH}" \
    BLR_INSTALL_SKIP_NVIDIA=true \
    BLR_INSTALL_SKIP_DOCKER_GROUP=true \
    DOCKER_INSTALLER_URL=https://get.docker.com \
    DOCKER_INSTALLER_SHA256=0000000000000000000000000000000000000000000000000000000000000000 \
    BLR_SECURITY_INSTALL_FIXTURE="${fixture_dir}/docker-install.sh" \
    BLR_SECURITY_EXEC_MARKER="${fixture_dir}/installer-executed" \
    BLR_SECURITY_SUDO_MARKER="${fixture_dir}/sudo-called" \
    bash "${installer}" --confirm I_UNDERSTAND --source-confirm I_REVIEWED_SOURCE >"${fixture_dir}/installer.out" 2>"${fixture_dir}/installer.err"; then
    fail "installer accepted a deliberately incorrect artifact digest"
fi
[[ ! -e "${fixture_dir}/sudo-called" ]] ||
    fail "installer invoked sudo before artifact verification"
[[ ! -e "${fixture_dir}/installer-executed" ]] ||
    fail "installer executed an artifact before digest verification (including root mode)"

fixture_sha256="$(sha256sum "${fixture_dir}/docker-install.sh" | awk '{print $1}')"
if PATH="${fixture_dir}/bin:${PATH}" \
    BLR_INSTALL_SKIP_NVIDIA=true \
    BLR_INSTALL_SKIP_DOCKER_GROUP=true \
    DOCKER_INSTALLER_URL=https://get.docker.com \
    DOCKER_INSTALLER_SHA256="${fixture_sha256}" \
    BLR_SECURITY_EFFECTIVE_URL=https://evil.invalid/get-docker.sh \
    BLR_SECURITY_INSTALL_FIXTURE="${fixture_dir}/docker-install.sh" \
    BLR_SECURITY_EXEC_MARKER="${fixture_dir}/installer-executed" \
    BLR_SECURITY_SUDO_MARKER="${fixture_dir}/sudo-called" \
    bash "${installer}" --confirm I_UNDERSTAND --source-confirm I_REVIEWED_SOURCE \
    >"${fixture_dir}/redirect.out" 2>"${fixture_dir}/redirect.err"; then
    fail 'installer accepted an artifact redirected to an unreviewed host'
fi
[[ ! -e "${fixture_dir}/installer-executed" ]] ||
    fail 'installer executed an artifact after an effective-host mismatch'

## The RPM NVIDIA path must consume the verified key and force signature checks even though
## NVIDIA's published repo currently says gpgcheck=0. Fake the host package manager so this
## fixture exercises the transformation without changing the test host.
rpm_bin="${fixture_dir}/rpm-bin"
mkdir -p "${rpm_bin}"
for command_name in bash env cp sha256sum awk sed grep mktemp rm chmod; do
    command_path="$(command -v "${command_name}")"
    [[ -n "${command_path}" ]] || fail "RPM fixture cannot find ${command_name}"
    ln -s "${command_path}" "${rpm_bin}/${command_name}"
done
cat >"${rpm_bin}/curl" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
output=''
write_out=''
url=''
while (($#)); do
    case "$1" in
        --output) output="$2"; shift 2 ;;
        --write-out) write_out="$2"; shift 2 ;;
        --*) shift ;;
        *) url="$1"; shift ;;
    esac
done
case "$url" in
    https://get.docker.com) cp "${BLR_SECURITY_RPM_DOCKER_FIXTURE}" "$output" ;;
    https://nvidia.github.io/libnvidia-container/gpgkey) cp "${BLR_SECURITY_RPM_KEY_FIXTURE}" "$output" ;;
    https://nvidia.github.io/libnvidia-container/stable/deb/nvidia-container-toolkit.list) cp "${BLR_SECURITY_RPM_DEB_FIXTURE}" "$output" ;;
    https://nvidia.github.io/libnvidia-container/stable/rpm/nvidia-container-toolkit.repo) cp "${BLR_SECURITY_RPM_REPO_FIXTURE}" "$output" ;;
    *) exit 1 ;;
esac
if [[ -n "$write_out" ]]; then
    printf '%s' "$url"
fi
EOF
cat >"${rpm_bin}/lshw" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' 'vendor: NVIDIA Corporation'
EOF
cat >"${rpm_bin}/nvidia-smi" <<'EOF'
#!/usr/bin/env bash
[[ "${1:-}" == '-L' ]]
EOF
cat >"${rpm_bin}/rpm" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >>"${BLR_SECURITY_RPM_LOG}"
[[ "${1:-}" == '--import' ]]
EOF
cat >"${rpm_bin}/install" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
args=("$@")
if [[ "${args[0]:-}" == '-m' && "${args[1]:-}" == '0644' && "${args[2]:-}" == *.secure.repo ]]; then
    cp "${args[2]}" "${BLR_SECURITY_RPM_CAPTURE}"
fi
EOF
cat >"${rpm_bin}/dnf" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >>"${BLR_SECURITY_RPM_LOG}"
EOF
cat >"${rpm_bin}/systemctl" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >>"${BLR_SECURITY_RPM_LOG}"
EOF
cat >"${rpm_bin}/sudo" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
exec "$@"
EOF
chmod +x "${rpm_bin}/curl" "${rpm_bin}/lshw" "${rpm_bin}/nvidia-smi" "${rpm_bin}/rpm" \
    "${rpm_bin}/install" "${rpm_bin}/dnf" "${rpm_bin}/systemctl" "${rpm_bin}/sudo"
rpm_docker_fixture="${fixture_dir}/rpm-docker-install.sh"
rpm_key_fixture="${fixture_dir}/nvidia-key.asc"
rpm_deb_fixture="${fixture_dir}/nvidia-deb.list"
rpm_repo_fixture="${fixture_dir}/nvidia.repo"
printf '%s\n' 'exit 0' >"${rpm_docker_fixture}"
printf '%s\n' 'fixture key' >"${rpm_key_fixture}"
printf '%s\n' 'deb https://nvidia.github.io/libnvidia-container/stable/deb/ /' >"${rpm_deb_fixture}"
cat >"${rpm_repo_fixture}" <<'EOF'
[nvidia-container-toolkit]
name=nvidia-container-toolkit
baseurl=https://nvidia.github.io/libnvidia-container/stable/rpm/$basearch
repo_gpgcheck=1
gpgcheck=0
enabled=1
gpgkey=https://nvidia.github.io/libnvidia-container/gpgkey

[nvidia-container-toolkit-experimental]
name=nvidia-container-toolkit-experimental
baseurl=https://nvidia.github.io/libnvidia-container/experimental/rpm/$basearch
repo_gpgcheck=1
gpgcheck=0
enabled=0
gpgkey=https://nvidia.github.io/libnvidia-container/gpgkey
EOF
rpm_docker_sha256="$(sha256sum "${rpm_docker_fixture}" | awk '{print $1}')"
rpm_key_sha256="$(sha256sum "${rpm_key_fixture}" | awk '{print $1}')"
rpm_deb_sha256="$(sha256sum "${rpm_deb_fixture}" | awk '{print $1}')"
rpm_repo_sha256="$(sha256sum "${rpm_repo_fixture}" | awk '{print $1}')"
rpm_log="${fixture_dir}/rpm.log"
rpm_capture="${fixture_dir}/nvidia.secure.repo"
if ! PATH="${rpm_bin}" \
    BLR_INSTALL_NVIDIA=y \
    NVIDIA_CONTAINER_TOOLKIT_VERSION=1.17.8-1 \
    BLR_INSTALL_SKIP_DOCKER_GROUP=true \
    DOCKER_INSTALLER_URL=https://get.docker.com \
    DOCKER_INSTALLER_SHA256="${rpm_docker_sha256}" \
    NVIDIA_GPGKEY_SHA256="${rpm_key_sha256}" \
    NVIDIA_DEB_REPO_SHA256="${rpm_deb_sha256}" \
    NVIDIA_RPM_REPO_SHA256="${rpm_repo_sha256}" \
    BLR_SECURITY_RPM_DOCKER_FIXTURE="${rpm_docker_fixture}" \
    BLR_SECURITY_RPM_KEY_FIXTURE="${rpm_key_fixture}" \
    BLR_SECURITY_RPM_DEB_FIXTURE="${rpm_deb_fixture}" \
    BLR_SECURITY_RPM_REPO_FIXTURE="${rpm_repo_fixture}" \
    BLR_SECURITY_RPM_LOG="${rpm_log}" \
    BLR_SECURITY_RPM_CAPTURE="${rpm_capture}" \
    /bin/bash "${installer}" --confirm I_UNDERSTAND --source-confirm I_REVIEWED_SOURCE \
    >"${fixture_dir}/rpm.out" 2>"${fixture_dir}/rpm.err"; then
    fail "NVIDIA RPM installer fixture failed: $(<"${fixture_dir}/rpm.err")"
fi
grep -Fxq -- '--import /etc/pki/rpm-gpg/nvidia-container-toolkit.gpg' "${rpm_log}" ||
    fail 'NVIDIA RPM installer did not import the retained verified key'
grep -Fxq -- 'install -y nvidia-container-toolkit-1.17.8-1' "${rpm_log}" ||
    fail 'NVIDIA RPM installer did not request the reviewed exact toolkit version'
[[ -s "${rpm_capture}" ]] || fail 'NVIDIA RPM installer did not install a transformed repo file'
grep -Fxq -- 'gpgcheck=1' "${rpm_capture}" ||
    fail 'NVIDIA RPM repo does not force package signature checks'
grep -Fxq -- 'repo_gpgcheck=1' "${rpm_capture}" ||
    fail 'NVIDIA RPM repo does not force metadata signature checks'
if grep -Eq '^gpgcheck=0$|^repo_gpgcheck=0$|^gpgkey=https?://' "${rpm_capture}"; then
    fail 'NVIDIA RPM repo retained an insecure signature setting or remote key'
fi
grep -Fq -- 'gpgkey=file://' "${rpm_capture}" ||
    fail 'NVIDIA RPM repo does not use the downloaded verified key'

## NVIDIA installation must stop before any package-manager use when the operator
## does not provide an exact toolkit version.
rpm_missing_log="${fixture_dir}/rpm-missing-version.log"
if PATH="${rpm_bin}" \
    BLR_INSTALL_NVIDIA=y \
    BLR_INSTALL_SKIP_DOCKER_GROUP=true \
    DOCKER_INSTALLER_URL=https://get.docker.com \
    DOCKER_INSTALLER_SHA256="${rpm_docker_sha256}" \
    NVIDIA_GPGKEY_SHA256="${rpm_key_sha256}" \
    NVIDIA_DEB_REPO_SHA256="${rpm_deb_sha256}" \
    NVIDIA_RPM_REPO_SHA256="${rpm_repo_sha256}" \
    BLR_SECURITY_RPM_DOCKER_FIXTURE="${rpm_docker_fixture}" \
    BLR_SECURITY_RPM_KEY_FIXTURE="${rpm_key_fixture}" \
    BLR_SECURITY_RPM_DEB_FIXTURE="${rpm_deb_fixture}" \
    BLR_SECURITY_RPM_REPO_FIXTURE="${rpm_repo_fixture}" \
    BLR_SECURITY_RPM_LOG="${rpm_missing_log}" \
    /bin/bash "${installer}" --confirm I_UNDERSTAND --source-confirm I_REVIEWED_SOURCE \
    >"${fixture_dir}/rpm-missing-version.out" 2>"${fixture_dir}/rpm-missing-version.err"; then
    fail 'NVIDIA RPM installer accepted a missing toolkit version'
fi
if [[ -e "${rpm_missing_log}" ]] && grep -Fq -- 'install -y' "${rpm_missing_log}"; then
    fail 'NVIDIA RPM installer used a package manager without an exact toolkit version'
fi

rpm_invalid_log="${fixture_dir}/rpm-invalid-version.log"
if PATH="${rpm_bin}" \
    BLR_INSTALL_NVIDIA=y \
    NVIDIA_CONTAINER_TOOLKIT_VERSION='1.17.8-1*' \
    BLR_INSTALL_SKIP_DOCKER_GROUP=true \
    DOCKER_INSTALLER_URL=https://get.docker.com \
    DOCKER_INSTALLER_SHA256="${rpm_docker_sha256}" \
    NVIDIA_GPGKEY_SHA256="${rpm_key_sha256}" \
    NVIDIA_DEB_REPO_SHA256="${rpm_deb_sha256}" \
    NVIDIA_RPM_REPO_SHA256="${rpm_repo_sha256}" \
    BLR_SECURITY_RPM_DOCKER_FIXTURE="${rpm_docker_fixture}" \
    BLR_SECURITY_RPM_KEY_FIXTURE="${rpm_key_fixture}" \
    BLR_SECURITY_RPM_DEB_FIXTURE="${rpm_deb_fixture}" \
    BLR_SECURITY_RPM_REPO_FIXTURE="${rpm_repo_fixture}" \
    BLR_SECURITY_RPM_LOG="${rpm_invalid_log}" \
    /bin/bash "${installer}" --confirm I_UNDERSTAND --source-confirm I_REVIEWED_SOURCE \
    >"${fixture_dir}/rpm-invalid-version.out" 2>"${fixture_dir}/rpm-invalid-version.err"; then
    fail 'NVIDIA RPM installer accepted a package selector instead of a version'
fi

## A malformed signature setting must fail before key import or package-manager use.
rpm_bad_repo_fixture="${fixture_dir}/nvidia-bad.repo"
sed 's/^gpgcheck=0$/gpgcheck=maybe/' "${rpm_repo_fixture}" >"${rpm_bad_repo_fixture}"
rpm_bad_repo_sha256="$(sha256sum "${rpm_bad_repo_fixture}" | awk '{print $1}')"
rpm_bad_log="${fixture_dir}/rpm-bad.log"
if PATH="${rpm_bin}" \
    BLR_INSTALL_NVIDIA=y \
    BLR_INSTALL_SKIP_DOCKER_GROUP=true \
    DOCKER_INSTALLER_URL=https://get.docker.com \
    DOCKER_INSTALLER_SHA256="${rpm_docker_sha256}" \
    NVIDIA_GPGKEY_SHA256="${rpm_key_sha256}" \
    NVIDIA_DEB_REPO_SHA256="${rpm_deb_sha256}" \
    NVIDIA_RPM_REPO_SHA256="${rpm_bad_repo_sha256}" \
    BLR_SECURITY_RPM_DOCKER_FIXTURE="${rpm_docker_fixture}" \
    BLR_SECURITY_RPM_KEY_FIXTURE="${rpm_key_fixture}" \
    BLR_SECURITY_RPM_DEB_FIXTURE="${rpm_deb_fixture}" \
    BLR_SECURITY_RPM_REPO_FIXTURE="${rpm_bad_repo_fixture}" \
    BLR_SECURITY_RPM_LOG="${rpm_bad_log}" \
    /bin/bash "${installer}" --confirm I_UNDERSTAND --source-confirm I_REVIEWED_SOURCE \
    >"${fixture_dir}/rpm-bad.out" 2>"${fixture_dir}/rpm-bad.err"; then
    fail 'NVIDIA RPM installer accepted malformed signature metadata'
fi
if [[ -e "${rpm_bad_log}" ]] && grep -Fq -- '--import ' "${rpm_bad_log}"; then
    fail 'NVIDIA RPM installer imported a key after malformed metadata'
fi

## Adversarial context inventory. BuildKit evaluates `.dockerignore` with Docker's own
## pattern matcher; do not replace this with a host-language glob approximation.
inventory="$(mktemp -d "${fixture_dir}/context.XXXXXX")"
mkdir -p \
    "${inventory}/.Env" \
    "${inventory}/.SSH" \
    "${inventory}/.AWS" \
    "${inventory}/.AZURE" \
    "${inventory}/.CONFIG/gh" \
    "${inventory}/.PIP" \
    "${inventory}/.OCI" \
    "${inventory}/.cargo" \
    "${inventory}/.vscode" \
    "${inventory}/nested/.sSh" \
    "${inventory}/nested/.eNv" \
    "${inventory}/nested/.aWs" \
    "${inventory}/nested/.aZuRe" \
    "${inventory}/nested/.cOnFiG/gcloud" \
    "${inventory}/nested/.kUbE" \
    "${inventory}/nested/.pIp" \
    "${inventory}/nested/.oCi" \
    "${inventory}/nested/.dOcKeR" \
    "${inventory}/nested/app" \
    "${inventory}/crates/src/feature" \
    "${inventory}/scripts/tools"
for relative in \
    ".env" \
    ".Env/credentials" \
    ".Envrc" \
    ".pypirc" \
    ".blr-repository-meta-excluded" \
    ".pip/pip.conf" \
    ".PIP/PIP.CONF" \
    ".terraformrc" \
    ".oci/config" \
    ".p8" \
    ".asc" \
    "ID_ED25519" \
    "id_ECDSA" \
    "id_DSA" \
    "id_XMSS" \
    "private-Key-material" \
    ".SSH/ID_ED25519.pub" \
    ".AWS/Credentials" \
    ".AZURE/CREDENTIALS" \
    ".CONFIG/gh/hosts.yml" \
    ".cargo/config.toml" \
    ".vscode/settings.json" \
    "SECRET" \
    "nested/.Env.local" \
    "nested/.eNv/keys" \
    "nested/.sSh/Id_Ed25519" \
    "nested/.sSh/id_rSa" \
    "nested/id_ED25519" \
    "nested/.aWs/CREDENTIALS" \
    "nested/.aZuRe/credentials" \
    "nested/.cOnFiG/gcloud/application_default_credentials.json" \
    "nested/.kUbE/Config" \
    "nested/.pIp/pip.conf" \
    "nested/.oCi/config" \
    "nested/kubeconfig" \
    "nested/KUBECONFIG.yaml" \
    "nested/.kubeconfig" \
    "nested/.dOcKeR/config.json" \
    "nested/app/private.pem" \
    "nested/app/server.key" \
    "nested/app/client.p12" \
    "nested/app/client.P8" \
    "nested/app/signature.ASC" \
    "nested/app/Service-Account.JSON" \
    "nested/app/PaSsWoRdS.txt" \
    "nested/app/API-ToKeN.txt" \
    "nested/app/SeCrEt.txt" \
    "nested/app/API_KEY" \
    "nested/app/.TFVARS" \
    "nested/app/backend.TFVARS.json" \
    "nested/app/terraform.TFSTATE" \
    "nested/.NeTrC"; do
    mkdir -p "${inventory}/$(dirname "${relative}")"
    printf '%s\n' secret >"${inventory}/${relative}"
done
copied_subtree_secrets=(
    "vendor/.m2/settings.xml"
    "vendor/.gradle/gradle.properties"
    "vendor/.composer/auth.json"
    "vendor/.npm/_auth"
    "vendor/.bundle/config"
    "vendor/.gitconfig"
    "vendor/.bash_history"
    "vendor/.zsh_history"
    "vendor/.fish_history"
    "vendor/.pgpass"
    "vendor/.my.cnf"
    "vendor/.yarnrc.yml"
    "vendor/service_account.json"
    "vendor/.nuget/NuGet/NuGet.Config"
    "vendor/private.jwk"
    "vendor/.git/config"
)
for subtree in crates scripts; do
    for relative in "${copied_subtree_secrets[@]}"; do
        mkdir -p "${inventory}/${subtree}/$(dirname "${relative}")"
        printf '%s\n' secret >"${inventory}/${subtree}/${relative}"
    done
done
: >"${inventory}/crates/src/feature/lib.rs"
: >"${inventory}/scripts/tools/ordinary.sh"
: >"${inventory}/nested/app/README.md"
: >"${inventory}/nested/app/source.rs"
cp "${REPOSITORY_DIR}/.dockerignore" "${inventory}/.dockerignore"
printf '%s\n' \
    'FROM scratch' \
    'COPY . /context' \
    'COPY crates /allowlisted/crates' \
    'COPY scripts /allowlisted/scripts' \
    >"${inventory}/context-probe.Dockerfile"

if ! command -v docker >/dev/null 2>&1; then
    fail 'Docker CLI unavailable: Docker context oracle is unavailable, not a green skip'
elif ! docker buildx version >/dev/null 2>&1; then
    fail 'Docker buildx unavailable: Docker context oracle is unavailable, not a green skip'
else
    context_output="$(mktemp -d "${fixture_dir}/context-output.XXXXXX")"
    context_log="${fixture_dir}/context-build.log"
    if ! docker buildx build --progress=quiet \
        --file "${inventory}/context-probe.Dockerfile" \
        --output "type=local,dest=${context_output}" \
        "${inventory}" >"${context_log}" 2>&1; then
        fail "Docker context probe failed: $(<"${context_log}")"
    fi
    context_root="${context_output}/context"
    expect_context_absent() {
        local relative="$1"
        [[ ! -e "${context_root}/${relative}" ]] ||
            fail "Docker context exposes ${relative@Q}"
    }
    expect_context_present() {
        local relative="$1"
        [[ -f "${context_root}/${relative}" ]] ||
            fail "Docker context dropped ordinary source ${relative@Q}"
    }
    for relative in \
        ".env" ".Env/credentials" ".Envrc" ".pypirc" ".blr-repository-meta-excluded" ".pip/pip.conf" ".PIP/PIP.CONF" ".terraformrc" ".oci/config" ".p8" ".asc" "ID_ED25519" "id_ECDSA" "id_DSA" "id_XMSS" "private-Key-material" ".SSH/ID_ED25519.pub" \
        ".AWS/Credentials" ".AZURE/CREDENTIALS" ".CONFIG/gh/hosts.yml" \
        ".cargo/config.toml" ".vscode/settings.json" "SECRET" \
        "nested/.Env.local" "nested/.eNv/keys" "nested/.sSh/Id_Ed25519" "nested/.sSh/id_rSa" \
        "nested/id_ED25519" "nested/.aWs/CREDENTIALS" "nested/.aZuRe/credentials" \
        "nested/.cOnFiG/gcloud/application_default_credentials.json" \
        "nested/.kUbE/Config" "nested/.pIp/pip.conf" "nested/.oCi/config" "nested/kubeconfig" "nested/KUBECONFIG.yaml" "nested/.kubeconfig" "nested/.dOcKeR/config.json" \
        "nested/app/private.pem" "nested/app/server.key" "nested/app/client.p12" "nested/app/client.P8" "nested/app/signature.ASC" \
        "nested/app/Service-Account.JSON" "nested/app/PaSsWoRdS.txt" \
        "nested/app/API-ToKeN.txt" "nested/app/SeCrEt.txt" "nested/app/API_KEY" "nested/app/.TFVARS" \
        "nested/app/backend.TFVARS.json" "nested/app/terraform.TFSTATE" "nested/.NeTrC"; do
        expect_context_absent "${relative}"
    done
    expect_context_present nested/app/README.md
    expect_context_present nested/app/source.rs
    expect_context_present crates/src/feature/lib.rs
    expect_context_present scripts/tools/ordinary.sh
    for subtree in crates scripts; do
        for relative in "${copied_subtree_secrets[@]}"; do
            expect_context_absent "${subtree}/${relative}"
            expect_context_absent "allowlisted/${subtree}/${relative}"
        done
    done
fi

echo "local security probe: all checks passed"
