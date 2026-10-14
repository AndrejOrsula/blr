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
  shift
  local entries
  entries="$(tar -tzf "${archive}")"
  local path
  for path in "$@"; do
    if grep -Fq "/${path}" <<<"${entries}"; then
      echo "ERROR: ${archive} contains repository-only path ${path}" >&2
      exit 1
    fi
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
  local -a prefix=("${CARGO_BIN}")
  if [[ -n "${patch_path}" ]]; then
    # Cargo's config value is TOML, so quote the absolute path once for the parser. This patch
    # makes the extracted blr archive consume the already-verified extracted blr_sys archive.
    prefix+=(--config "patch.crates-io.blr_sys.path=\"${patch_path}\"")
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

if blr_package_stage_create "${REPO_ROOT}" "${TARGET_DIR}" "${WORK_DIR}" \
  "${CARGO_BIN}" "${ALLOW_DIRTY}"; then
  :
else
  stage_status=$?
  exit "${stage_status}"
fi
SYS_ARCHIVE="${BLR_PACKAGE_STAGE_SYS_ARCHIVE}"
assert_archive_excludes "${SYS_ARCHIVE}" \
  "examples/generate.rs" \
  "tests/codegen_contract.rs" \
  "tests/generated_drift.rs" \
  "tests/support/provenance.rs"
SYS_ROOT="$(extract_archive "${SYS_ARCHIVE}" "${WORK_DIR}/sys")"
run_matrix blr_sys "${SYS_ROOT}"
SYS_ROOT="$(cd "${SYS_ROOT}" && pwd)"
BLR_ARCHIVE="${BLR_PACKAGE_STAGE_BLR_ARCHIVE}"
assert_archive_excludes "${BLR_ARCHIVE}" \
  "tests/ci_contract.rs" \
  "tests/package_contract.rs" \
  "tests/schema_parity.rs" \
  "tests/tooling_contract.rs" \
  "tests/tracing_contract.rs"
BLR_ROOT="$(extract_archive "${BLR_ARCHIVE}" "${WORK_DIR}/blr")"
run_matrix blr "${BLR_ROOT}" "${SYS_ROOT}"

echo "package gate: PASS — blr_sys then blr archives; locked build/test/doc matrices passed for --no-default-features and --all-features"
