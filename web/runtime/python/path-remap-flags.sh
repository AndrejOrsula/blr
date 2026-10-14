#!/usr/bin/env bash

# Print shell-quoted Clang prefix-map options from alternating physical/logical
# roots. Callers pass nested roots before their parents.
blr_cpython_path_remap_flags() {
  if (($# == 0 || $# % 2 != 0)); then
    echo 'path remaps require ROOT PREFIX pairs' >&2
    return 2
  fi
  local -a flags=()
  local root logical quoted option
  while (($#)); do
    root="$1"
    logical="$2"
    shift 2
    [[ "$root" = /* && "$logical" = /* ]] || {
      echo 'path remap roots and prefixes must be absolute' >&2
      return 2
    }
    for option in -ffile-prefix-map -fmacro-prefix-map; do
      printf -v quoted '%q' "$option=$root=$logical"
      flags+=("$quoted")
    done
  done
  printf '%s' "${flags[*]}"
}
