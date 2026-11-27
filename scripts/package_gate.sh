#!/usr/bin/env bash
#
# Build, package, extract, and test the two published crates. `blr` depends on `blr_sys`,
# so the raw crate is packaged and verified first. The shared package-stage seam then prepares the
# registry-shaped hand-layer archive from a temporary plain root; the same root can be used by
# a later publisher to prove that verification and publication select identical archive bytes.
#
# Usage:
#   scripts/package_gate.sh [--allow-dirty] [--target-dir DIR]
#
# `--allow-dirty` is for local WIP audits only. Trusted release callers leave it off and therefore
# retain Cargo's clean-worktree requirement. Every package and extracted-crate command is locked.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=scripts/package_stage.lib.sh
source "${REPO_ROOT}/scripts/package_stage.lib.sh"
# Release callers use the toolchain-selected `cargo` on PATH. Reject an ambient executable
# override so an unreviewed CARGO path cannot replace the package verifier.
if [[ -n "${CARGO:-}" ]]; then
  echo "ERROR: CARGO executable override is not supported; use the selected cargo on PATH" >&2
  exit 1
fi
if ! CARGO_BIN="$(type -P cargo)" || [[ -z "${CARGO_BIN}" ]]; then
  echo "ERROR: cargo executable is unavailable on PATH" >&2
  exit 1
fi
TARGET_DIR=''
ALLOW_DIRTY=0

usage() {
  cat >&2 <<'EOF'
usage: scripts/package_gate.sh [--allow-dirty] [--target-dir DIR]

Package both crates, extract their archives, and run locked build/test/doc matrices for
--no-default-features and --all-features. `--allow-dirty` is local WIP-only. An explicit
--target-dir must name an empty directory so stale package output cannot be reused.
Standalone consumer lock inspection uses PYO3_PYTHON (or python3) and requires Python 3.11+.
Cargo and rustc use the toolchain selected from the checkout unless RUSTUP_TOOLCHAIN is set.
EOF
}

while (($#)); do
  case "$1" in
    --allow-dirty)
      ALLOW_DIRTY=1
      shift
      ;;
    --target-dir)
      [[ $# -ge 2 ]] || { usage; exit 2; }
      TARGET_DIR="$2"
      shift 2
      ;;
    --help|-h)
      usage
      exit 0
      ;;
    *)
      usage
      exit 2
      ;;
  esac
done

# Resolve relative target paths against the repository root before inspecting them and before
# Cargo uses them. This keeps the stale-output guard and the package commands on the same path.
cd "${REPO_ROOT}"

# Cargo is a rustup proxy on normal developer installations. It re-reads rust-toolchain.toml in
# each working directory, so the staged and extracted roots could otherwise select a different
# default. Freeze the checkout selection for every Cargo/rustc child; preserve an explicit override.
if [[ -z "${RUSTUP_TOOLCHAIN:-}" ]]; then
  if command -v rustup >/dev/null 2>&1; then
    if active_toolchain="$(rustup show active-toolchain)"; then
      RUSTUP_TOOLCHAIN="${active_toolchain%% *}"
      if [[ -z "${RUSTUP_TOOLCHAIN}" ]]; then
        echo "ERROR: rustup returned no active toolchain for ${REPO_ROOT}" >&2
        exit 1
      fi
      export RUSTUP_TOOLCHAIN
    else
      echo "ERROR: failed to resolve the Rust toolchain selected from ${REPO_ROOT}" >&2
      exit 1
    fi
  fi
fi

PYTHON_BIN="${PYO3_PYTHON:-python3}"
if ! "${PYTHON_BIN}" -c 'import sys, tomllib; sys.exit(0 if sys.version_info >= (3, 11) else 1)' \
  >/dev/null 2>&1; then
  echo "ERROR: standalone consumer lock inspection requires Python 3.11+ with tomllib: ${PYTHON_BIN}" >&2
  exit 1
fi

if [[ -z "${TARGET_DIR}" ]]; then
  TARGET_DIR="$(mktemp -d -t blr-package-target.XXXXXX)"
  REMOVE_TARGET=1
else
  if [[ -L "${TARGET_DIR}" ]]; then
    echo "ERROR: explicit package target must not be a symlink: ${TARGET_DIR}" >&2
    exit 1
  fi
  if [[ -e "${TARGET_DIR}" && ! -d "${TARGET_DIR}" ]]; then
    echo "ERROR: explicit package target is not a directory: ${TARGET_DIR}" >&2
    exit 1
  fi
  mkdir -p "${TARGET_DIR}"
  # An explicit target is caller-owned, so never delete it. Requiring an empty directory
  # makes stale package archives impossible to select accidentally.
  stale_entry=''
  if stale_entry="$(find "${TARGET_DIR}" -mindepth 1 -maxdepth 1 -print -quit)"; then
    :
  else
    find_status=$?
    echo "ERROR: failed to inspect explicit package target: ${TARGET_DIR}" >&2
    exit "${find_status}"
  fi
  if [[ -n "${stale_entry}" ]]; then
    echo "ERROR: explicit package target must be empty (stale entry: ${stale_entry})" >&2
    exit 1
  fi
  REMOVE_TARGET=0
fi

WORK_DIR="$(mktemp -d -t blr-package-gate.XXXXXX)"

cleanup() {
  local original_status=$? cleanup_status=0 status
  trap - EXIT
  if blr_package_stage_cleanup; then
    :
  else
    status=$?
    echo "package gate: ERROR: package-stage cleanup failed (status ${status})" >&2
    cleanup_status=${status}
  fi
  if rm -rf -- "${WORK_DIR}"; then
    :
  else
    status=$?
    echo "package gate: ERROR: failed to remove work directory ${WORK_DIR} (status ${status})" >&2
    ((cleanup_status != 0)) || cleanup_status=${status}
  fi
  if [[ -e "${WORK_DIR}" || -L "${WORK_DIR}" ]]; then
    echo "package gate: ERROR: work directory remains after cleanup: ${WORK_DIR}" >&2
    ((cleanup_status != 0)) || cleanup_status=1
  fi
  if ((REMOVE_TARGET)); then
    if rm -rf -- "${TARGET_DIR}"; then
      :
    else
      status=$?
      echo "package gate: ERROR: failed to remove target directory ${TARGET_DIR} (status ${status})" >&2
      ((cleanup_status != 0)) || cleanup_status=${status}
    fi
    if [[ -e "${TARGET_DIR}" || -L "${TARGET_DIR}" ]]; then
      echo "package gate: ERROR: target directory remains after cleanup: ${TARGET_DIR}" >&2
      ((cleanup_status != 0)) || cleanup_status=1
    fi
  fi
  ((original_status == 0)) || exit "${original_status}"
  ((cleanup_status == 0)) || exit "${cleanup_status}"
}

trap cleanup EXIT

assert_archive_excludes() {
  local archive="$1"
  local manifest="$2"
  local crate_root="${archive##*/}"
  crate_root="${crate_root%.crate}"
  local entries paths
  local -a package_excludes=()
  entries="$(tar -tzf "${archive}")"
  if paths="$("${PYTHON_BIN}" - "${manifest}" <<'PY'
import sys
import tomllib

with open(sys.argv[1], "rb") as manifest_file:
    package = tomllib.load(manifest_file).get("package", {})
for path in package.get("exclude", []):
    print(path)
PY
  )"; then
    mapfile -t package_excludes <<<"${paths}"
  else
    echo "ERROR: failed to read package exclusions from ${manifest}" >&2
    exit 1
  fi
  local path
  for path in "${package_excludes[@]}"; do
    while IFS= read -r entry; do
      if [[ "${entry}" == "${crate_root}/${path}" ]] \
        || [[ "${path}" == */ && "${entry}" == "${crate_root}/${path}"* ]]; then
        echo "ERROR: ${archive} contains repository-only path ${path}" >&2
        exit 1
      fi
    done <<<"${entries}"
  done
}

extract_archive() {
  local archive="$1"
  local output="$2"
  local discovery="${WORK_DIR}/extract-roots.nul"
  local find_status
  mkdir -p "${output}"
  tar -xzf "${archive}" -C "${output}"
  local -a roots=()
  if find "${output}" -mindepth 1 -maxdepth 1 -type d -print0 >"${discovery}"; then
    :
  else
    find_status=$?
    echo "ERROR: failed to discover extracted crate root in ${output}" >&2
    exit "${find_status}"
  fi
  mapfile -d '' -t roots <"${discovery}"
  if ((${#roots[@]} != 1)); then
    echo "ERROR: expected exactly one extracted crate root for ${archive}" >&2
    printf '  | %s\n' "${roots[@]}" >&2
    exit 1
  fi
  printf '%s\n' "${roots[0]}"
}

run_matrix() {
  local crate="$1"
  local root="$2"
  local patch_path="${3:-}"
  local build_target="${WORK_DIR}/target-${crate}"
  local quoted_patch
  local -a prefix=("${CARGO_BIN}")
  if [[ -n "${patch_path}" ]]; then
    # Cargo's config value is TOML, so quote the absolute path once for the parser. This patch
    # makes the extracted blr archive consume the already-verified extracted blr_sys archive.
    if quoted_patch="$(blr_package_stage_toml_quote "${patch_path}")"; then
      :
    else
      return $?
    fi
    prefix+=(--config "patch.crates-io.blr_sys.path=${quoted_patch}")
  fi

  echo "== extracted ${crate}: locked feature matrix =="
  for features in --no-default-features --all-features; do
    echo "-- ${crate} ${features}: build"
    (
      cd "${root}"
      CARGO_TARGET_DIR="${build_target}" "${prefix[@]}" build --locked "${features}"
    )
    echo "-- ${crate} ${features}: test --all-targets"
    (
      cd "${root}"
      CARGO_TARGET_DIR="${build_target}" "${prefix[@]}" test --locked --all-targets "${features}" -- --test-threads=1
    )
    echo "-- ${crate} ${features}: test --doc"
    (
      cd "${root}"
      RUSTDOCFLAGS="-D warnings" CARGO_TARGET_DIR="${build_target}" "${prefix[@]}" test --locked --doc "${features}"
    )
    echo "-- ${crate} ${features}: doc"
    (
      cd "${root}"
      RUSTDOCFLAGS="-D warnings" CARGO_TARGET_DIR="${build_target}" "${prefix[@]}" doc --locked --no-deps "${features}"
    )
  done
}

run_logged_cargo() {
  local label="$1" stdout_path="$2" stderr_path="$3" status
  shift 3
  printf 'COMMAND:'
  printf ' %q' "$@"
  printf '\n'
  if CARGO_NET_OFFLINE=true CARGO_TARGET_DIR="${WORK_DIR}/consumer-target" \
    "$@" >"${stdout_path}" 2>"${stderr_path}"; then
    cat "${stdout_path}"
    cat "${stderr_path}" >&2
  else
    status=$?
    cat "${stdout_path}"
    cat "${stderr_path}" >&2
    echo "consumer ${label}: failed (status ${status}); stdout: ${stdout_path}; stderr: ${stderr_path}" >&2
    return "${status}"
  fi
}

require_test_completion() {
  local label="$1" stdout_path="$2"
  if ! grep -Eq 'test result: ok\.[[:space:]]+[1-9][0-9]* passed;[[:space:]]+0 failed;' \
    "${stdout_path}"; then
    echo "consumer ${label}: cargo test exited successfully without a passing test result" >&2
    return 1
  fi
}

run_consumer() {
  local blr_root="$1" sys_root="$2"
  local consumer_root="${WORK_DIR}/consumer app"
  local log_root="${WORK_DIR}/consumer-logs"
  local quoted_blr quoted_sys
  local -a prefix=("${CARGO_BIN}")
  if quoted_blr="$(blr_package_stage_toml_quote "${blr_root}")" \
    && quoted_sys="$(blr_package_stage_toml_quote "${sys_root}")"; then
    :
  else
    return 1
  fi
  mkdir -p -- "${consumer_root}/src" "${log_root}"
  # The fixture manifest is its own workspace root (`[workspace]`), yet the gate still runs a copy:
  # the copy receives the extracted archive's Cargo.lock without writing a lockfile into the
  # checkout, and its space-containing path exercises argument and TOML quoting.
  cp -- "${REPO_ROOT}/scripts/package_gate_consumer/Cargo.toml" "${consumer_root}/Cargo.toml"
  cp -- "${REPO_ROOT}/scripts/package_gate_consumer/src/main.rs" "${consumer_root}/src/main.rs"
  [[ -f "${blr_root}/Cargo.lock" ]] || {
    echo "ERROR: extracted blr archive has no Cargo.lock to seed the consumer" >&2
    return 1
  }
  cp -- "${blr_root}/Cargo.lock" "${consumer_root}/Cargo.lock"

  # Both extracted packages are local Cargo patches; the fixture manifest itself has only one
  # direct dependency (`blr`). JSON string escaping is valid TOML basic-string escaping and keeps
  # spaces, quotes, backslashes and embedded newlines inside a single Cargo argument.
  prefix+=(
    --config "patch.crates-io.blr.path=${quoted_blr}"
    --config "patch.crates-io.blr_sys.path=${quoted_sys}"
  )
  local -a seed_prefix=("${CARGO_BIN}")
  seed_prefix+=(--config "patch.crates-io.blr_sys.path=${quoted_sys}")
  run_logged_cargo seed-metadata "${log_root}/seed-metadata.json" "${log_root}/seed-metadata.stderr.log" \
    "${seed_prefix[@]}" metadata --offline --locked --all-features --format-version 1 \
    --manifest-path "${blr_root}/Cargo.toml"
  run_logged_cargo metadata "${log_root}/metadata.json" "${log_root}/metadata.stderr.log" \
    "${prefix[@]}" metadata --offline --all-features --format-version 1 \
    --manifest-path "${consumer_root}/Cargo.toml"
  # The validated PyO3 interpreter runs the lock inspection; an explicit failure return keeps
  # the consumer check fail-closed whether or not errexit applies at the call site.
  if ! "${PYTHON_BIN}" "${REPO_ROOT}/scripts/package_gate_consumer/check_lock.py" \
    "${blr_root}/Cargo.lock" "${consumer_root}/Cargo.lock" \
    "${log_root}/seed-metadata.json" "${log_root}/metadata.json"; then
    return 1
  fi

  for features in --no-default-features --all-features; do
    local label="${features#--}"
    local run_log="${log_root}/${label}-run.log"
    local run_stderr="${log_root}/${label}-run.stderr.log"
    run_logged_cargo "${label}" "${run_log}" "${run_stderr}" \
      "${prefix[@]}" run --locked "${features}" \
      --manifest-path "${consumer_root}/Cargo.toml"
    if ! grep -Fq 'BLR_DOWNSTREAM_CONSUMER_PASS' "${run_log}"; then
      echo "consumer ${label}: command exited successfully without BLR_DOWNSTREAM_CONSUMER_PASS" >&2
      return 1
    fi

    local test_log="${log_root}/${label}-test.log"
    local test_stderr="${log_root}/${label}-test.stderr.log"
    run_logged_cargo "${label} test" "${test_log}" "${test_stderr}" \
      "${prefix[@]}" test --locked "${features}" \
      --manifest-path "${consumer_root}/Cargo.toml"
    require_test_completion "${label}" "${test_log}"
  done
}

if blr_package_stage_create "${REPO_ROOT}" "${TARGET_DIR}" "${WORK_DIR}" \
  "${CARGO_BIN}" "${ALLOW_DIRTY}"; then
  :
else
  stage_status=$?
  exit "${stage_status}"
fi
SYS_ARCHIVE="${BLR_PACKAGE_STAGE_SYS_ARCHIVE}"
assert_archive_excludes "${SYS_ARCHIVE}" "${REPO_ROOT}/crates/blr_sys/Cargo.toml"
SYS_ROOT="$(extract_archive "${SYS_ARCHIVE}" "${WORK_DIR}/sys")"
run_matrix blr_sys "${SYS_ROOT}"
SYS_ROOT="$(cd "${SYS_ROOT}" && pwd)"
BLR_ARCHIVE="${BLR_PACKAGE_STAGE_BLR_ARCHIVE}"
assert_archive_excludes "${BLR_ARCHIVE}" "${REPO_ROOT}/crates/blr/Cargo.toml"
BLR_ROOT="$(extract_archive "${BLR_ARCHIVE}" "${WORK_DIR}/blr")"
run_matrix blr "${BLR_ROOT}" "${SYS_ROOT}"
run_consumer "${BLR_ROOT}" "${SYS_ROOT}"

echo "package gate: PASS — blr_sys then blr archives; locked build/test/doc matrices and standalone consumer passed for --no-default-features and --all-features"
