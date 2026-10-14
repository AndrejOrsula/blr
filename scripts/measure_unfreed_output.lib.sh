#!/usr/bin/env bash

# Create a new measurement output directory without following or reusing a caller path.
blr_mem01_prepare_output() {
  local repo_root=$1 requested_out=${2:-} parent base repo_real candidate

  repo_real=$(cd -- "$repo_root" && pwd -P) || return 1
  if [[ -z "$requested_out" ]]; then
    mktemp -d /tmp/blr_mem01.XXXXXX
    return
  fi

  if [[ -e "$requested_out" || -L "$requested_out" ]]; then
    printf 'ERROR: --out must name a new directory path: %s\n' "$requested_out" >&2
    return 1
  fi
  parent=$(dirname -- "$requested_out")
  base=$(basename -- "$requested_out")
  if [[ "$base" == . || "$base" == .. || ! -d "$parent" ]]; then
    printf 'ERROR: --out parent must already exist and be a directory: %s\n' "$parent" >&2
    return 1
  fi
  parent=$(cd -P -- "$parent" && pwd) || return 1
  candidate="$parent/$base"
  case "$candidate/" in
    "$repo_real/"*)
      printf 'ERROR: --out cannot be inside the repository: %s\n' "$candidate" >&2
      return 1
      ;;
  esac
  if ! mkdir -- "$candidate"; then
    printf 'ERROR: could not claim new --out directory: %s\n' "$candidate" >&2
    return 1
  fi
  [[ -d "$candidate" && ! -L "$candidate" ]] || {
    printf 'ERROR: --out is not a real directory: %s\n' "$candidate" >&2
    return 1
  }
  printf '%s\n' "$candidate"
}
