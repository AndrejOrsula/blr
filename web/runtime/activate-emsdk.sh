#!/usr/bin/env bash

blr_activate_emsdk() {
  local emsdk="$1"
  local requested_cache="${2:-}"
  local caller_cache="${EM_CACHE:-}"
  local effective_cache actual_cache sdk_cache

  [[ "$emsdk" = /* && -f "$emsdk/emsdk_env.sh" ]] || {
    printf 'invalid absolute Emscripten SDK path: %s\n' "$emsdk" >&2
    return 2
  }

  emsdk="$(realpath -e -- "$emsdk")" || return
  sdk_cache="$(realpath -e -- "$emsdk/upstream/emscripten/cache")" || {
    echo 'pinned Emscripten SDK cache is missing' >&2
    return 2
  }

  if [[ -z "$requested_cache" && -n "$caller_cache" ]]; then
    requested_cache="$caller_cache"
  fi

  [[ -n "$requested_cache" ]] || {
    echo 'an isolated Emscripten cache is required; pass --em-cache or set EM_CACHE' >&2
    return 2
  }
  [[ "$requested_cache" = /* && -d "$requested_cache" && -w "$requested_cache" ]] || {
    echo 'isolated Emscripten cache must be an existing writable absolute directory' >&2
    return 2
  }
  effective_cache="$(realpath -e -- "$requested_cache")" || return
  case "$effective_cache/" in
    "$sdk_cache/"*) echo 'isolated Emscripten cache is inside the SDK cache' >&2; return 2 ;;
  esac
  case "$sdk_cache/" in
    "$effective_cache/"*) echo 'isolated Emscripten cache contains the SDK cache' >&2; return 2 ;;
  esac

  # shellcheck source=/dev/null
  source "$emsdk/emsdk_env.sh" >/dev/null || {
    echo 'failed to activate the selected Emscripten SDK' >&2
    return 1
  }
  export EM_CONFIG="$emsdk/.emscripten"
  export EM_CACHE="$effective_cache"

  actual_cache="$(em-config CACHE)" || {
    echo 'em-config could not report the effective cache' >&2
    return 1
  }
  actual_cache="$(realpath -e -- "$actual_cache")" || return
  [[ "$actual_cache" = "$effective_cache" ]] || {
    printf 'effective Emscripten cache mismatch: expected %s, got %s\n' "$effective_cache" "$actual_cache" >&2
    return 1
  }

  BLR_EFFECTIVE_EM_CACHE="$effective_cache"
  printf 'BLR_EM_CACHE_OK %s\n' "$BLR_EFFECTIVE_EM_CACHE"
}
