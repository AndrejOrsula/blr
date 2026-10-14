#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
source "$SCRIPT_DIR/path_guard.sh"
cache_root=""
emsdk=""
sysroot=""
jobs=4
while (($#)); do
  case "$1" in
    --cache-root) cache_root="${2:?}"; shift 2 ;;
    --emsdk) emsdk="${2:?}"; shift 2 ;;
    --sysroot) sysroot="${2:?}"; shift 2 ;;
    --jobs) jobs="${2:?}"; shift 2 ;;
    -h|--help)
      printf '%s\n' 'Usage: build-dependencies.sh --cache-root DIR --emsdk DIR --sysroot ABSENT_DIR [--jobs 1..4]'
      exit 0
      ;;
    *) printf 'unknown option: %s\n' "$1" >&2; exit 2 ;;
  esac
done
[[ -n "$cache_root" && -n "$emsdk" && -n "$sysroot" ]] || { echo 'cache-root, emsdk, and sysroot are required' >&2; exit 2; }
cache_root="$(blr_runtime_require_outside_checkout "$cache_root" cache-root "$REPO_ROOT")"
[[ "$sysroot" = /* && "$emsdk" = /* ]] || { echo 'sysroot and emsdk must be absolute' >&2; exit 2; }
sysroot="$(blr_runtime_canonical_path "$sysroot")"
emsdk="$(realpath -e -- "$emsdk")"
blr_runtime_require_disjoint "$cache_root" cache-root "$emsdk" emsdk
em_cache="${EM_CACHE:-}"
[[ "$em_cache" = /* && -d "$em_cache" && -w "$em_cache" ]] || { echo 'EM_CACHE must name an existing writable absolute directory' >&2; exit 2; }
em_cache="$(realpath -e -- "$em_cache")"
blr_runtime_require_disjoint "$cache_root" cache-root "$em_cache" em-cache
blr_runtime_require_disjoint "$emsdk" emsdk "$em_cache" em-cache
[[ "$jobs" =~ ^[1-4]$ ]] || { echo 'jobs must be between 1 and 4' >&2; exit 2; }
[[ -f "$emsdk/emsdk_env.sh" ]] || { echo 'emsdk path is invalid' >&2; exit 2; }
[[ ! -e "$sysroot" ]] || { echo 'sysroot must be absent; use a new private root' >&2; exit 2; }
[[ "$sysroot/" = "$cache_root/"* ]] || { echo 'sysroot must resolve inside the explicitly owned cache root' >&2; exit 2; }
blr_runtime_require_disjoint "$sysroot" sysroot "$cache_root/dependencies" dependency-sources-and-builds
if [[ ! -e "$cache_root/.blr-runtime-cache-v1" ]]; then
  if [[ -n "$(find "$cache_root" -mindepth 1 -maxdepth 1 -print -quit 2>/dev/null)" ]]; then
    echo 'cache-root is nonempty and lacks .blr-runtime-cache-v1 ownership marker' >&2
    exit 2
  fi
  mkdir -p "$cache_root"
  : > "$cache_root/.blr-runtime-cache-v1"
fi
export BLR_RUNTIME_CACHE_ROOT="$cache_root"
export BLR_RUNTIME_SYSROOT="$sysroot"
export BLR_RUNTIME_JOBS="$jobs"
export EMSDK="$emsdk"

for name in zlib jpeg png zstd fmt eigen brotli freetype imath libdeflate openjph openexr expat yamlcpp pystring minizip ocio robinmap tiff oiio; do
  script="$SCRIPT_DIR/dependencies/scripts/build_${name}.sh"
  [[ -x "$script" ]] || { echo "missing dependency recipe: $script" >&2; exit 1; }
  printf 'BUILD_WASM_DEP %s\n' "$name"
  "$script"
done
printf 'WASM_DEPENDENCIES_OK sysroot=%s\n' "$sysroot"
