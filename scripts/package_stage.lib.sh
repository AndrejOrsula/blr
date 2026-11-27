# shellcheck shell=bash
# shellcheck disable=SC2034 # sourced values are consumed by package and publisher callers
# Shared Cargo package staging seam (sourced, not executed).
#
# blr_package_stage_create <repo-root> <target-dir> <work-dir> <cargo-bin> <allow-dirty> [MODE]
#   Packages blr_sys from the checkout, then packages blr from the same temporary plain staging
#   root after replacing its path dependency with the registry-shaped dependency that a published
#   crate carries. The function exports:
#
#     BLR_PACKAGE_STAGE_ROOT
#     BLR_PACKAGE_STAGE_BLR_MANIFEST
#     BLR_PACKAGE_STAGE_SYS_ARCHIVE
#     BLR_PACKAGE_STAGE_BLR_ARCHIVE
#
#   The caller owns the target and work directories. Call blr_package_stage_cleanup before
#   removing the work directory so the temporary staging root is removed as well.
#
# Both verification and publication use this exact same temporary plain staging root. The source SHA
# and tag
# bind the staged bytes to the reviewed checkout in the release artifact; no copied lock or VCS
# metadata is treated as publication proof. Dirty source overlays are retained only for the
# explicit local --allow-dirty audit. MODE defaults to `verify`; `publisher` disables build
# verification and runs Cargo from the caller-owned work directory with absolute manifests.

if [[ "${BASH_SOURCE[0]}" == "${0}" ]]; then
  echo "ERROR: package_stage.lib.sh must be sourced" >&2
  exit 2
fi

BLR_PACKAGE_STAGE_ROOT=''
BLR_PACKAGE_STAGE_BLR_MANIFEST=''
BLR_PACKAGE_STAGE_SYS_ARCHIVE=''
BLR_PACKAGE_STAGE_BLR_ARCHIVE=''

blr_package_stage_error() {
  echo "package stage: $*" >&2
  return 1
}

# TOML basic-string quoting for Cargo --config values. Keep paths as one argument while escaping
# syntax significant to TOML; reject control bytes that the string format cannot represent.
blr_package_stage_toml_quote() {
  local value="$1"
  if [[ "${value//[$'\n\t\r']/}" == *[[:cntrl:]]* ]]; then
    blr_package_stage_error 'path contains a control character that a TOML basic string cannot carry'
    return 1
  fi
  value="${value//\\/\\\\}"
  value="${value//\"/\\\"}"
  value="${value//$'\n'/\\n}"
  value="${value//$'\t'/\\t}"
  value="${value//$'\r'/\\r}"
  printf '\"%s\"' "${value}"
}

blr_package_stage_copy_path() {
  local repo_root="$1"
  local stage_root="$2"
  local relative="$3"
  local source="${repo_root}/${relative}"
  local destination="${stage_root}/${relative}"

  rm -rf -- "${destination}"
  if [[ -e "${source}" || -L "${source}" ]]; then
    mkdir -p -- "$(dirname -- "${destination}")"
    cp -a -- "${source}" "${destination}"
  fi
}

blr_package_stage_cleanup() {
  local stage_root="${BLR_PACKAGE_STAGE_ROOT:-}"
  local cleanup_status
  BLR_PACKAGE_STAGE_ROOT=''
  BLR_PACKAGE_STAGE_BLR_MANIFEST=''

  [[ -n "${stage_root}" ]] || return 0
  if rm -rf -- "${stage_root}"; then
    :
  else
    cleanup_status=$?
    blr_package_stage_error "failed to remove staging root: ${stage_root}"
    return "${cleanup_status}"
  fi
  if [[ -e "${stage_root}" || -L "${stage_root}" ]]; then
    blr_package_stage_error "staging root remains after cleanup: ${stage_root}"
    return 1
  fi
}

blr_package_stage_cleanup_after_failure() {
  local cleanup_status
  if blr_package_stage_cleanup; then
    return 0
  else
    cleanup_status=$?
  fi
  blr_package_stage_error "cleanup also failed after package-stage error (status ${cleanup_status})"
  return 0
}

blr_package_stage_find_archive() {
  local target_dir="$1"
  local crate="$2"
  local work_dir="$3"
  local output_name="$4"
  local listing="${work_dir}/package-${crate}.nul"
  local find_status
  local -a archives=()

  if find "${target_dir}/package" -maxdepth 1 -type f -name "${crate}-*.crate" -print0 \
    >"${listing}"; then
    :
  else
    find_status=$?
    blr_package_stage_error "failed to discover ${crate} package archive in ${target_dir}/package"
    return "${find_status}"
  fi
  mapfile -d '' -t archives <"${listing}"
  if ((${#archives[@]} != 1)); then
    blr_package_stage_error "expected exactly one ${crate} package archive in ${target_dir}/package"
    printf '  | %s\n' "${archives[@]}" >&2
    return 1
  fi
  printf -v "${output_name}" '%s' "${archives[0]}"
}

blr_package_stage_create() {
  if (($# < 5 || $# > 6)); then
    blr_package_stage_error \
      'usage: blr_package_stage_create REPO_ROOT TARGET_DIR WORK_DIR CARGO_BIN ALLOW_DIRTY [MODE]'
    return 2
  fi

  local repo_root="$1"
  local target_dir="$2"
  local work_dir="$3"
  local cargo_bin="$4"
  local allow_dirty="$5"
  local mode="${6:-verify}"
  local target_input="$2"
  local stage_root="${work_dir}/blr-stage"
  local quoted_patch quote_status
  local -a package_args=()
  local status_output

  [[ -d "${repo_root}" && ! -L "${repo_root}" ]] || {
    blr_package_stage_error "repository root is missing or a symlink: ${repo_root}"
    return 1
  }
  [[ -d "${target_dir}" && ! -L "${target_dir}" ]] || {
    blr_package_stage_error "package target is missing or a symlink: ${target_dir}"
    return 1
  }
  [[ -d "${work_dir}" && ! -L "${work_dir}" ]] || {
    blr_package_stage_error "work directory is missing or a symlink: ${work_dir}"
    return 1
  }
  # Cargo resolves --target-dir from each command's working directory. Canonicalize once so the
  # checkout package and staged package always share the caller-selected target directory.
  if target_dir="$(cd -- "${target_dir}" && pwd)"; then
    :
  else
    blr_package_stage_error "failed to resolve package target directory: ${target_input}"
    return 1
  fi
  [[ -x "${cargo_bin}" ]] || {
    blr_package_stage_error "cargo executable is missing or not executable: ${cargo_bin}"
    return 1
  }
  [[ "${allow_dirty}" == 0 || "${allow_dirty}" == 1 ]] || {
    blr_package_stage_error "allow-dirty flag must be 0 or 1"
    return 1
  }
  [[ "${mode}" == verify || "${mode}" == publisher ]] || {
    blr_package_stage_error "mode must be verify or publisher"
    return 1
  }
  [[ ! -e "${stage_root}" && ! -L "${stage_root}" ]] || {
    blr_package_stage_error "staging root already exists: ${stage_root}"
    return 1
  }

  if [[ "${allow_dirty}" == 0 ]]; then
    if status_output="$(git -C "${repo_root}" status --porcelain --untracked-files=all)"; then
      :
    else
      blr_package_stage_error "failed to inspect checkout status"
      return 1
    fi
    if [[ -n "${status_output}" ]]; then
      blr_package_stage_error \
        'checkout is dirty; omit --allow-dirty only for a clean release candidate'
      return 1
    fi
  fi

  BLR_PACKAGE_STAGE_ROOT="${stage_root}"
  BLR_PACKAGE_STAGE_BLR_MANIFEST="${stage_root}/crates/blr/Cargo.toml"
  BLR_PACKAGE_STAGE_SYS_ARCHIVE=''
  BLR_PACKAGE_STAGE_BLR_ARCHIVE=''

  mkdir -p -- "${stage_root}/crates"

  # Overlay the current checkout into the shared staging root. Package and publisher flows call
  # this function, so the absence of a VCS directory is intentional and deterministic.
  local relative
  for relative in .gitignore Cargo.toml Cargo.lock README.md LICENSE LICENSE-MIT LICENSE-APACHE; do
    blr_package_stage_copy_path "${repo_root}" "${stage_root}" "${relative}"
  done
  blr_package_stage_copy_path "${repo_root}" "${stage_root}" crates/blr

  # The temporary workspace contains only the hand-layer member. Cargo then emits the same
  # normalized registry dependency that cargo publish uses after blr_sys is available.
  sed -i '/^[[:space:]]*"crates\/blr_sys",[[:space:]]*$/d' "${stage_root}/Cargo.toml"
  sed -i 's/path[[:space:]]*=[[:space:]]*"\.\.\/blr_sys",[[:space:]]*//' \
    "${BLR_PACKAGE_STAGE_BLR_MANIFEST}"
  if grep -Fq '"crates/blr_sys"' "${stage_root}/Cargo.toml" \
    || grep -Fq 'path = "../blr_sys"' "${BLR_PACKAGE_STAGE_BLR_MANIFEST}"; then
    blr_package_stage_error 'failed to make the hand-layer manifest registry-shaped'
    blr_package_stage_cleanup_after_failure
    return 1
  fi

  package_args=("${cargo_bin}" package --locked --package blr_sys --target-dir "${target_dir}")
  if [[ "${mode}" == publisher ]]; then
    package_args+=(--no-verify --manifest-path "${repo_root}/Cargo.toml")
  fi
  if [[ "${allow_dirty}" == 1 ]]; then
    package_args+=(--allow-dirty)
  fi
  echo '== package blr_sys ==' >&2
  if [[ "${mode}" == publisher ]]; then
    if ! (cd "${work_dir}" && "${package_args[@]}"); then
      blr_package_stage_error 'blr_sys packaging failed'
      blr_package_stage_cleanup_after_failure
      return 1
    fi
  elif ! (cd "${repo_root}" && "${package_args[@]}"); then
    blr_package_stage_error 'blr_sys packaging failed'
    blr_package_stage_cleanup_after_failure
    return 1
  fi
  local archive_status
  if blr_package_stage_find_archive "${target_dir}" blr_sys "${work_dir}" \
    BLR_PACKAGE_STAGE_SYS_ARCHIVE; then
    :
  else
    archive_status=$?
    blr_package_stage_cleanup_after_failure
    return "${archive_status}"
  fi

  # The manifest rewrite is intentional. A plain staging root has no VCS dirty state; retain the
  # flag only for the caller's explicit local WIP mode so the release path stays locked down.
  if quoted_patch="$(blr_package_stage_toml_quote "${repo_root}/crates/blr_sys")"; then
    :
  else
    quote_status=$?
    blr_package_stage_cleanup_after_failure
    return "${quote_status}"
  fi
  package_args=(
    "${cargo_bin}"
    --config "patch.crates-io.blr_sys.path=${quoted_patch}"
    package
    --locked
    --package blr
    --manifest-path "${BLR_PACKAGE_STAGE_BLR_MANIFEST}"
    --target-dir "${target_dir}"
  )
  if [[ "${mode}" == publisher ]]; then
    package_args+=(--no-verify)
  fi
  if [[ "${allow_dirty}" == 1 ]]; then
    package_args+=(--allow-dirty)
  fi
  echo '== package blr (shared registry-shaped staging root) ==' >&2
  if [[ "${mode}" == publisher ]]; then
    if ! (cd "${work_dir}" && "${package_args[@]}"); then
      blr_package_stage_error 'blr packaging failed'
      blr_package_stage_cleanup_after_failure
      return 1
    fi
  elif ! (cd "${stage_root}" && "${package_args[@]}"); then
    blr_package_stage_error 'blr packaging failed'
    blr_package_stage_cleanup_after_failure
    return 1
  fi
  if blr_package_stage_find_archive "${target_dir}" blr "${work_dir}" \
    BLR_PACKAGE_STAGE_BLR_ARCHIVE; then
    :
  else
    archive_status=$?
    blr_package_stage_cleanup_after_failure
    return "${archive_status}"
  fi
}
