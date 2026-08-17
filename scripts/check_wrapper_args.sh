#!/usr/bin/env bash
#
# TOOL-01 regression probe: the Docker/devcontainer wrapper scripts must preserve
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
# Wired into the host gate by crates/blr/tests/tooling_contract.rs; also runnable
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
    hits="$(printf '%s\n' "${out}" | grep -Fxc -- "${expect}" || true)"
    if [[ "${hits}" != 1 ]]; then
        fail "${label}" "expected exactly one argv line equal to <${expect}>, got ${hits}" "${out}"
        return 0
    fi
    if printf '%s\n' "${out}" | grep -Fxq -- "armed.probe"; then
        fail "${label}" "glob was expanded (argv contains armed.probe)" "${out}"
        return 0
    fi
    if printf '%s\n' "${out}" | grep -Fxq -- "a" || printf '%s\n' "${out}" | grep -Fxq -- "b"; then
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
probe "run.bash -v" "/probe host dir/${TRICKY}:/x:ro" \
    "${REPO_ROOT}/.docker/run.bash" -v "/probe host dir/${TRICKY}:/x:ro" echo ok
probe "run.bash -e" "PROBE=${TRICKY}" "${REPO_ROOT}/.docker/run.bash" -e "PROBE=${TRICKY}" echo ok

## dev.bash — passes through run.bash (development-volume path)
probe "dev.bash CMD" "${TRICKY}" "${REPO_ROOT}/.docker/dev.bash" echo "${TRICKY}"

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
if printf '%s\n' "${out}" | grep -Eq -- '^--gpus(=|$)|^--runtime$|^--device=|^--group-add$'; then
    fail "run.bash ENABLE_GPU=false" "GPU flags present despite the explicit opt-out" "${out}"
else
    echo "ok: run.bash ENABLE_GPU=false (argv has no GPU flags)"
fi

if [[ "${FAILURES}" -gt 0 ]]; then
    echo "wrapper argument-path probe: ${FAILURES}/${CHECKS} check(s) FAILED"
    exit 1
fi
echo "wrapper argument-path probe: all ${CHECKS} checks passed"
