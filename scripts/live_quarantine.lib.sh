# shellcheck shell=bash
# shellcheck disable=SC2094 # the loader only reads; error reporting never writes the input path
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
#   HARD-FAILS (return 1) when the quarantine file is missing, an entry is
#   malformed/duplicated, an entry has incomplete metadata, an Upstream that is
#   neither a concrete URL nor an existing repository path, or an entry matches
#   no existing crates/blr/tests/<entry>.rs or crates/blr_sys/tests/<entry>.rs
#   (staleness guard: a renamed/deleted test must not leave a silent stale entry).
#
# blr_load_live_baseline <repo_root>
#   Loads the versioned minimum runnable-test count into
#   BLR_LIVE_MIN_RUNNABLE_TESTS. The baseline is deliberately separate from the
#   quarantine inventory: additive tests raise observed evidence naturally, while
#   removals require an explicit reviewed baseline change.
#
# blr_is_quarantined <binary_name>
#   Returns 0 when the binary is quarantined.

blr__trim() {
  local value="$1"
  # Bash's character-class patterns preserve internal whitespace, which matters
  # for human-readable reason/upstream fields.
  value="${value#"${value%%[![:space:]]*}"}"
  value="${value%"${value##*[![:space:]]}"}"
  printf '%s' "${value}"
}

blr__quarantine_error() {
  local path="$1" line_no="$2" message="$3"
  echo "ERROR: ${path}:${line_no}: ${message}" >&2
  return 1
}

blr__valid_date() {
  local value="$1"
  [[ "${value}" =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]] || return 1
  local year=$((10#${value:0:4})) month=$((10#${value:5:2})) day=$((10#${value:8:2}))
  local maximum
  case "${month}" in
    1|3|5|7|8|10|12) maximum=31 ;;
    4|6|9|11) maximum=30 ;;
    2)
      maximum=28
      if (( year % 400 == 0 || (year % 4 == 0 && year % 100 != 0) )); then
        maximum=29
      fi
      ;;
    *) return 1 ;;
  esac
  (( day >= 1 && day <= maximum ))
}

blr__valid_upstream() {
  local repo_root="$1" value="$2" reference
  # An external report must begin with a concrete URL, not prose or a bare host.
  # A trailing parenthetical explanation is permitted, just like for a local
  # reproduction path.
  reference="${value%%[[:space:]]*}"
  if [[ "${reference}" =~ ^https?://[^[:space:]]+$ ]]; then
    return 0
  fi

  # In-repository reproductions may carry a parenthetical explanation after
  # the path. Resolve only the first whitespace-delimited token and reject
  # traversal/absolute paths before checking the repository file.
  [[ -n "${reference}" ]] || return 1
  case "${reference}" in
    /*|../*|*/../*|./*|*/./*) return 1 ;;
  esac
  [[ -f "${repo_root}/${reference}" ]]
}

blr__valid_positive_int64() {
  local value="$1" prefix last
  [[ "${value}" =~ ^[0-9]+$ ]] || return 1
  [[ "${value}" != 0* ]] || return 1
  # Bash arithmetic is signed 64-bit on the supported runners. Keep the
  # parser itself inside that range so later numeric comparisons cannot fail
  # open on an implementation-defined oversized literal.
  if (( ${#value} > 19 )); then
    return 1
  fi
  if (( ${#value} == 19 )); then
    prefix="${value:0:18}"
    last="${value:18:1}"
    if (( prefix > 922337203685477580 )) \
       || { (( prefix == 922337203685477580 )) && (( last > 7 )); }; then
      return 1
    fi
  fi
  return 0
}

blr_validate_only_filters() {
  local repo_root="$1"
  shift
  local name
  for name in "$@"; do
    if [[ "${name}" == lib ]]; then
      continue
    fi
    if [[ ! "${name}" =~ ^[A-Za-z0-9][A-Za-z0-9_-]*$ \
       || ( ! -f "${repo_root}/crates/blr/tests/${name}.rs" \
       && ! -f "${repo_root}/crates/blr_sys/tests/${name}.rs" ) ]]; then
      echo "ERROR: --only filter names unknown test binary: ${name}" >&2
      return 1
    fi
  done
  return 0
}

blr_load_quarantine() {
  local repo_root="$1"
  local quarantine_path="${BLR_LIVE_QUARANTINE:-${repo_root}/scripts/live_quarantine.txt}"
  BLR_QUARANTINE=()
  if [[ ! -f "${quarantine_path}" ]]; then
    echo "ERROR: live quarantine file not found: ${quarantine_path}" >&2
    return 1
  fi

  local line raw comment data entry line_no=0
  local metadata_active=false metadata_field=''
  local metadata_entry='' metadata_reason='' metadata_date='' metadata_upstream=''
  local entry_seen=false reason_seen=false date_seen=false upstream_seen=false
  local previous

  while IFS= read -r line || [[ -n "${line}" ]]; do
    line_no=$((line_no + 1))
    raw="${line%$'\r'}"

    if [[ "${raw}" == \#* ]]; then
      # Remove only the comment marker. Keep the remaining indentation so
      # continuation lines can be distinguished from unknown metadata fields.
      comment="${raw#\#}"
      if [[ "${comment}" =~ ^[[:space:]]*Entry:[[:space:]]*(.*)$ ]]; then
        if [[ "${metadata_active}" == true ]]; then
          blr__quarantine_error "${quarantine_path}" "${line_no}" \
            "metadata block for '${metadata_entry}' has no quarantine entry line"
          return $?
        fi
        metadata_active=true
        metadata_field='entry'
        metadata_entry="$(blr__trim "${BASH_REMATCH[1]}")"
        metadata_reason=''
        metadata_date=''
        metadata_upstream=''
        entry_seen=true
        reason_seen=false
        date_seen=false
        upstream_seen=false
        continue
      fi

      if [[ "${metadata_active}" != true ]]; then
        # Header/prose comments are allowed outside an entry block.
        continue
      fi

      if [[ "${comment}" =~ ^[[:space:]]*Reason:[[:space:]]*(.*)$ ]]; then
        if [[ "${reason_seen}" == true ]]; then
          blr__quarantine_error "${quarantine_path}" "${line_no}" \
            "duplicate Reason field for '${metadata_entry}'"
          return $?
        fi
        reason_seen=true
        metadata_field='reason'
        metadata_reason="$(blr__trim "${BASH_REMATCH[1]}")"
        continue
      fi
      if [[ "${comment}" =~ ^[[:space:]]*Date:[[:space:]]*(.*)$ ]]; then
        if [[ "${date_seen}" == true ]]; then
          blr__quarantine_error "${quarantine_path}" "${line_no}" \
            "duplicate Date field for '${metadata_entry}'"
          return $?
        fi
        date_seen=true
        metadata_field='date'
        metadata_date="$(blr__trim "${BASH_REMATCH[1]}")"
        continue
      fi
      if [[ "${comment}" =~ ^[[:space:]]*Upstream:[[:space:]]*(.*)$ ]]; then
        if [[ "${upstream_seen}" == true ]]; then
          blr__quarantine_error "${quarantine_path}" "${line_no}" \
            "duplicate Upstream field for '${metadata_entry}'"
          return $?
        fi
        upstream_seen=true
        metadata_field='upstream'
        metadata_upstream="$(blr__trim "${BASH_REMATCH[1]}")"
        continue
      fi

      # Separator and blank comments may close a metadata block visually. A
      # continuation must be indented by at least two spaces after '#'; this
      # prevents an unknown '# Field: value' from being silently accepted.
      local trimmed_comment
      trimmed_comment="$(blr__trim "${comment}")"
      if [[ -z "${trimmed_comment}" || "${trimmed_comment}" =~ ^-{3,}$ ]]; then
        metadata_field=''
        continue
      fi
      if [[ "${comment}" == "  "* && -n "${metadata_field}" ]]; then
        local continuation
        continuation="$(blr__trim "${comment}")"
        case "${metadata_field}" in
          entry) metadata_entry+=" ${continuation}" ;;
          reason) metadata_reason+=" ${continuation}" ;;
          date) metadata_date+=" ${continuation}" ;;
          upstream) metadata_upstream+=" ${continuation}" ;;
        esac
        continue
      fi
      blr__quarantine_error "${quarantine_path}" "${line_no}" \
        "unknown or malformed metadata for '${metadata_entry}'"
      return $?
    fi

    # A non-comment line is one binary entry. Inline comments are allowed only
    # when separated from the name by whitespace; names themselves never contain
    # '#'. A comment marker must start in column one so indentation cannot hide a
    # malformed entry from the parser.
    if [[ "${raw}" =~ ^[[:space:]]+\# ]]; then
      blr__quarantine_error "${quarantine_path}" "${line_no}" \
        "comment markers must start in column one"
      return $?
    fi
    data="${raw}"
    if [[ "${data}" == *\#* ]]; then
      local before_hash="${data%%#*}"
      [[ "${before_hash}" =~ [[:space:]]$ ]] || {
        blr__quarantine_error "${quarantine_path}" "${line_no}" \
          "entry has an invalid inline comment boundary"
        return $?
      }
      data="${before_hash}"
    fi
    entry="$(blr__trim "${data}")"
    [[ -z "${entry}" ]] && continue

    if [[ "${metadata_active}" != true ]]; then
      blr__quarantine_error "${quarantine_path}" "${line_no}" \
        "entry '${entry}' has no preceding metadata block"
      return $?
    fi
    if [[ ! "${entry}" =~ ^[A-Za-z0-9][A-Za-z0-9_-]*$ ]]; then
      blr__quarantine_error "${quarantine_path}" "${line_no}" \
        "invalid quarantine binary name '${entry}'"
      return $?
    fi
    if [[ "${metadata_entry}" != "${entry}" ]]; then
      blr__quarantine_error "${quarantine_path}" "${line_no}" \
        "metadata Entry '${metadata_entry}' does not match '${entry}'"
      return $?
    fi
    if [[ "${entry_seen}" != true || "${reason_seen}" != true \
       || "${date_seen}" != true || "${upstream_seen}" != true \
       || -z "${metadata_reason}" || -z "${metadata_date}" \
       || -z "${metadata_upstream}" ]]; then
      blr__quarantine_error "${quarantine_path}" "${line_no}" \
        "incomplete metadata for '${entry}' (need Entry, Reason, Date, Upstream)"
      return $?
    fi
    if ! blr__valid_date "${metadata_date}"; then
      blr__quarantine_error "${quarantine_path}" "${line_no}" \
        "Date for '${entry}' must be a valid YYYY-MM-DD date"
      return $?
    fi
    if ! blr__valid_upstream "${repo_root}" "${metadata_upstream}"; then
      blr__quarantine_error "${quarantine_path}" "${line_no}" \
        "Upstream for '${entry}' must be an http(s) URL or an existing repository path"
      return $?
    fi
    for previous in "${BLR_QUARANTINE[@]:-}"; do
      if [[ "${previous}" == "${entry}" ]]; then
        blr__quarantine_error "${quarantine_path}" "${line_no}" \
          "duplicate quarantine entry '${entry}'"
        return $?
      fi
    done
    if [[ ! -f "${repo_root}/crates/blr/tests/${entry}.rs" \
       && ! -f "${repo_root}/crates/blr_sys/tests/${entry}.rs" ]]; then
      blr__quarantine_error "${quarantine_path}" "${line_no}" \
        "stale quarantine entry '${entry}': no matching test file"
      return $?
    fi
    BLR_QUARANTINE+=("${entry}")
    metadata_active=false
    metadata_field=''
    metadata_entry=''
    metadata_reason=''
    metadata_date=''
    metadata_upstream=''
    entry_seen=false
    reason_seen=false
    date_seen=false
    upstream_seen=false
  done <"${quarantine_path}"

  if [[ "${metadata_active}" == true ]]; then
    blr__quarantine_error "${quarantine_path}" "${line_no}" \
      "metadata block for '${metadata_entry}' has no quarantine entry line"
    return $?
  fi
  return 0
}

blr_load_live_baseline() {
  local repo_root="$1"
  local file="${repo_root}/scripts/live_test_baseline.txt"
  if [[ ! -f "${file}" ]]; then
    echo "ERROR: live-test baseline file not found: ${file}" >&2
    return 1
  fi

  local line value line_no=0 seen=false
  BLR_LIVE_MIN_RUNNABLE_TESTS=''
  while IFS= read -r line || [[ -n "${line}" ]]; do
    line_no=$((line_no + 1))
    line="${line%$'\r'}"
    line="${line%%#*}"
    line="$(blr__trim "${line}")"
    [[ -z "${line}" ]] && continue
    if [[ "${line}" =~ ^MIN_RUNNABLE_TESTS=([0-9]+)$ ]]; then
      if [[ "${seen}" == true ]]; then
        echo "ERROR: ${file}:${line_no}: duplicate MIN_RUNNABLE_TESTS" >&2
        return 1
      fi
      seen=true
      value="${BASH_REMATCH[1]}"
      if ! blr__valid_positive_int64 "${value}"; then
        echo "ERROR: ${file}:${line_no}: MIN_RUNNABLE_TESTS must be a canonical nonzero integer within signed 64-bit range" >&2
        return 1
      fi
      # shellcheck disable=SC2034 # consumed by both sourced runner scripts
      BLR_LIVE_MIN_RUNNABLE_TESTS="${value}"
      continue
    fi
    echo "ERROR: ${file}:${line_no}: expected MIN_RUNNABLE_TESTS=<positive integer>" >&2
    return 1
  done <"${file}"
  if [[ "${seen}" != true ]]; then
    echo "ERROR: ${file}: missing MIN_RUNNABLE_TESTS" >&2
    return 1
  fi
  return 0
}

blr_is_quarantined() {
  local bin="$1" q
  for q in "${BLR_QUARANTINE[@]:-}"; do
    [[ "${q}" == "${bin}" ]] && return 0
  done
  return 1
}
