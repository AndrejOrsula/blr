#!/usr/bin/env bash
#
# Build, package, extract, and test the two published crates. `blr` depends on `blr_sys`,
# so the raw crate is packaged and verified first. Cargo cannot resolve a not-yet-published path
# dependency while preparing a registry-shaped hand-layer archive, so the gate uses a temporary
# registry-shaped workspace for that packaging step. The normalized archive still contains the
# registry dependency used by a published `blr` crate; the extracted hand-layer matrix below uses
# the already-verified extracted raw archive.
#
# Usage:
#   scripts/package_gate.sh [--allow-dirty] [--target-dir DIR]
#
# `--allow-dirty` is for local WIP audits only. Trusted release callers leave it off and therefore
# retain Cargo's clean-worktree requirement. Every package and extracted-crate command is locked.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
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
  rm -rf "${WORK_DIR}"
  if ((REMOVE_TARGET)); then
    rm -rf "${TARGET_DIR}"
  fi
}

trap cleanup EXIT

package_crate() {
  local crate="$1"
  local -a args=(package --locked --package "${crate}" --target-dir "${TARGET_DIR}")
  if ((ALLOW_DIRTY)); then
    args+=(--allow-dirty)
  fi
  echo "== package ${crate} =="
  "${CARGO_BIN}" "${args[@]}"
}

single_archive() {
  local crate="$1"
  local discovery="${WORK_DIR}/archive-${crate}.nul"
  local find_status
  local -a archives=()
  if find "${TARGET_DIR}/package" -maxdepth 1 -type f -name "${crate}-*.crate" -print0 >"${discovery}"; then
    :
  else
    find_status=$?
    echo "ERROR: failed to discover ${crate} package archive in ${TARGET_DIR}/package" >&2
    exit "${find_status}"
  fi
  mapfile -d '' -t archives <"${discovery}"
  if ((${#archives[@]} != 1)); then
    echo "ERROR: expected exactly one ${crate} package archive in ${TARGET_DIR}/package" >&2
    printf '  | %s\n' "${archives[@]}" >&2
    exit 1
  fi
  printf '%s\n' "${archives[0]}"
}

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

package_crate blr_sys
SYS_ARCHIVE="$(single_archive blr_sys)"
assert_archive_excludes "${SYS_ARCHIVE}" \
  "examples/generate.rs" \
  "tests/codegen_contract.rs" \
  "tests/generated_drift.rs" \
  "tests/support/provenance.rs"
SYS_ROOT="$(extract_archive "${SYS_ARCHIVE}" "${WORK_DIR}/sys")"
run_matrix blr_sys "${SYS_ROOT}"

# Cargo's package resolver rewrites a path dependency to a registry dependency. Until blr_sys is
# published, prepare the hand-layer archive from a disposable copy whose manifest has the
# registry-shaped dependency and whose workspace patch points at the checked-out raw crate. The
# exact archive-to-archive proof below uses SYS_ROOT, so this preparation copy cannot conceal a
# mismatch in the published blr_sys contents.
SYS_ROOT="$(cd "${SYS_ROOT}" && pwd)"
BLR_STAGE="${WORK_DIR}/blr-stage"
mkdir -p "${BLR_STAGE}/crates"
cp -a "${REPO_ROOT}/Cargo.toml" "${REPO_ROOT}/Cargo.lock" "${REPO_ROOT}/README.md" "${BLR_STAGE}/"
cp -a "${REPO_ROOT}/crates/blr" "${BLR_STAGE}/crates/blr"
sed -i '/"crates\/blr_sys"/d' "${BLR_STAGE}/Cargo.toml"
sed -i 's/path = "..\/blr_sys", //' "${BLR_STAGE}/crates/blr/Cargo.toml"
BLR_PACKAGE_CONFIG="patch.crates-io.blr_sys.path=\"${REPO_ROOT}/crates/blr_sys\""
echo "== package blr (registry-shaped disposable workspace) =="
BLR_PACKAGE_ARGS=(
  --config "${BLR_PACKAGE_CONFIG}"
  package
  --locked
  --package blr
  --manifest-path "${BLR_STAGE}/crates/blr/Cargo.toml"
  --target-dir "${TARGET_DIR}"
)
if ((ALLOW_DIRTY)); then
  BLR_PACKAGE_ARGS+=(--allow-dirty)
fi
"${CARGO_BIN}" "${BLR_PACKAGE_ARGS[@]}"
BLR_ARCHIVE="$(single_archive blr)"
assert_archive_excludes "${BLR_ARCHIVE}" \
  "tests/ci_contract.rs" \
  "tests/package_contract.rs" \
  "tests/schema_parity.rs" \
  "tests/tooling_contract.rs" \
  "tests/tracing_contract.rs"
BLR_ROOT="$(extract_archive "${BLR_ARCHIVE}" "${WORK_DIR}/blr")"
run_matrix blr "${BLR_ROOT}" "${SYS_ROOT}"

echo "package gate: PASS — blr_sys then blr archives; locked build/test/doc matrices passed for --no-default-features and --all-features"
