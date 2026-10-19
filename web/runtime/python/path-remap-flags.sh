#!/usr/bin/env bash

# Print shell-quoted Clang prefix-map options from alternating physical/logical
# roots. Clang and GCC apply the last matching map, so callers list parent roots
# before the roots nested inside them; a nested root listed first would be
# overridden by its parent's map. The caller's order is kept so the emitted flags
# do not depend on the physical path lengths.
blr_cpython_path_remap_flags() {
  if (($# == 0 || $# % 2 != 0)); then
    echo 'path remaps require ROOT PREFIX pairs' >&2
    return 2
  fi
  local -a roots=() flags=()
  local root logical earlier quoted option
  while (($#)); do
    root="$1"
    logical="$2"
    shift 2
    [[ "$root" = /* && "$logical" = /* ]] || {
      echo 'path remap roots and prefixes must be absolute' >&2
      return 2
    }
    for earlier in "${roots[@]}"; do
      [[ "$earlier" != "$root"* ]] || {
        echo "path remap root must precede the roots nested inside it: $root" >&2
        return 2
      }
    done
    roots+=("$root")
    for option in -ffile-prefix-map -fmacro-prefix-map; do
      printf -v quoted '%q' "$option=$root=$logical"
      flags+=("$quoted")
    done
  done
  printf '%s' "${flags[*]}"
}
