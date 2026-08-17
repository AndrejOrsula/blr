# shellcheck shell=bash
# Shared quarantine loader for the live-suite runners (sourced, not executed).
#
# Single source of truth for quarantined live test binaries: scripts/live_quarantine.txt
# (override with BLR_LIVE_QUARANTINE=<file> for regression tests only). Both
# scripts/run_live_tests.sh and scripts/collect_live_tests.sh source this file so the
# parsing and the staleness guard cannot drift between the fail-fast gate and the
# triage collector.
#
# blr_load_quarantine <repo_root>
#   Populates the BLR_QUARANTINE array with the quarantined binary names.
#   HARD-FAILS (return 1) when the quarantine file is missing or when any entry
#   matches no existing crates/blr/tests/<entry>.rs or crates/blr_sys/tests/<entry>.rs
#   (staleness guard: a renamed/deleted test must not leave a silent stale entry).
#
# blr_is_quarantined <binary_name>
#   Returns 0 when the binary is quarantined.

blr_load_quarantine() {
  local repo_root="$1"
  local file="${BLR_LIVE_QUARANTINE:-${repo_root}/scripts/live_quarantine.txt}"
  BLR_QUARANTINE=()
  if [[ ! -f "${file}" ]]; then
    echo "ERROR: live quarantine file not found: ${file}" >&2
    return 1
  fi
  local line entry
  while IFS= read -r line || [[ -n "${line}" ]]; do
    entry="${line%%#*}"            # strip comments
    entry="${entry//[[:space:]]/}" # strip whitespace
    [[ -z "${entry}" ]] && continue
    if [[ ! -f "${repo_root}/crates/blr/tests/${entry}.rs" \
       && ! -f "${repo_root}/crates/blr_sys/tests/${entry}.rs" ]]; then
      echo "ERROR: stale quarantine entry '${entry}' in ${file}:" >&2
      echo "  no crates/blr/tests/${entry}.rs or crates/blr_sys/tests/${entry}.rs exists." >&2
      echo "  Remove the entry or fix its name (staleness guard)." >&2
      return 1
    fi
    BLR_QUARANTINE+=("${entry}")
  done <"${file}"
  return 0
}

blr_is_quarantined() {
  local bin="$1" q
  for q in "${BLR_QUARANTINE[@]:-}"; do
    [[ "${q}" == "${bin}" ]] && return 0
  done
  return 1
}
