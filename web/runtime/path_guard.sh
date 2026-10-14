#!/usr/bin/env bash
# Shared path validation for runtime scripts. Callers must pass absolute paths.
umask 077

blr_runtime_canonical_path() {
  realpath -m -- "$1"
}

blr_runtime_require_outside_checkout() {
  local path="$1" label="$2" checkout="$3" canonical
  [[ "$path" = /* ]] || { printf '%s must be absolute: %s\n' "$label" "$path" >&2; return 2; }
  canonical="$(blr_runtime_canonical_path "$path")"
  checkout="$(blr_runtime_canonical_path "$checkout")"
  case "$canonical/" in
    "$checkout/"*) printf '%s must resolve outside the checkout: %s\n' "$label" "$canonical" >&2; return 2 ;;
  esac
  printf '%s\n' "$canonical"
}

blr_runtime_require_not_within() {
  local path="$1" label="$2" parent="$3" canonical parent_canonical
  canonical="$(blr_runtime_canonical_path "$path")"
  parent_canonical="$(blr_runtime_canonical_path "$parent")"
  case "$canonical/" in
    "$parent_canonical/"*) printf '%s must resolve outside %s: %s\n' "$label" "$parent_canonical" "$canonical" >&2; return 2 ;;
  esac
  printf '%s\n' "$canonical"
}

blr_runtime_require_disjoint() {
  local left="$1" left_label="$2" right="$3" right_label="$4"
  left="$(blr_runtime_canonical_path "$left")"
  right="$(blr_runtime_canonical_path "$right")"
  case "$left/" in "$right/"*) printf '%s overlaps %s: %s\n' "$left_label" "$right_label" "$left" >&2; return 2;; esac
  case "$right/" in "$left/"*) printf '%s overlaps %s: %s\n' "$right_label" "$left_label" "$right" >&2; return 2;; esac
}
