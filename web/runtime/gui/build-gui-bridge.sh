#!/usr/bin/env bash
set -euo pipefail
# Build the standard bridge archive through a private-cache environment adapter, then attest the
# archive, its receipt, the exact SDK and that adapter for the GUI configure and build steps. The
# headless build consumes the same archive and receipt.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
RUNTIME_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
REPO_ROOT="$(cd "$RUNTIME_DIR/../.." && pwd)"
# shellcheck source=web/runtime/path_guard.sh
source "$RUNTIME_DIR/path_guard.sh"

cache_root=""
emsdk=""
rust_root=""
sysroot=""
bridge_em_cache=""
jobs=4
build_id=main
while (($#)); do
  case "$1" in
    --cache-root) cache_root="${2:?}"; shift 2 ;;
    --emsdk) emsdk="${2:?}"; shift 2 ;;
    --rust-root) rust_root="${2:?}"; shift 2 ;;
    --sysroot) sysroot="${2:?}"; shift 2 ;;
    --bridge-em-cache) bridge_em_cache="${2:?}"; shift 2 ;;
    --jobs) jobs="${2:?}"; shift 2 ;;
    --build-id) build_id="${2:?}"; shift 2 ;;
    -h|--help)
      printf '%s\n' 'Usage: build-gui-bridge.sh --cache-root DIR --emsdk DIR --rust-root DIR --sysroot DIR --bridge-em-cache ABSENT_DIR [--build-id ID] [--jobs 1..4]'
      exit 0
      ;;
    *) printf 'unknown option: %s\n' "$1" >&2; exit 2 ;;
  esac
done
[[ "$build_id" =~ ^[a-zA-Z0-9][a-zA-Z0-9._-]*$ ]] || { echo 'build-id must be a simple identifier' >&2; exit 2; }
[[ -n "$cache_root" && -n "$emsdk" && -n "$rust_root" && -n "$sysroot" && -n "$bridge_em_cache" ]] || {
  echo 'all input roots and the bridge Emscripten cache are required' >&2
  exit 2
}
for path in "$cache_root" "$emsdk" "$rust_root" "$sysroot" "$bridge_em_cache"; do
  [[ "$path" = /* ]] || { echo 'all paths must be absolute' >&2; exit 2; }
done
[[ ! -e "$bridge_em_cache" && ! -L "$bridge_em_cache" ]] || { echo 'bridge Emscripten cache must not already exist' >&2; exit 2; }
cache_root="$(blr_runtime_require_outside_checkout "$cache_root" cache-root "$REPO_ROOT")"
emsdk="$(realpath -e -- "$emsdk")"
bridge_parent="$(realpath -e -- "$(dirname -- "$bridge_em_cache")")"
bridge_em_cache="$bridge_parent/$(basename -- "$bridge_em_cache")"
# The adapter names both paths inside single-quoted shell words.
[[ "$emsdk$bridge_em_cache" != *"'"* && "$emsdk$bridge_em_cache" != *$'\n'* ]] || {
  echo 'emsdk and bridge cache paths cannot contain single quotes or newlines' >&2
  exit 2
}
suffix=""
[[ "$build_id" = main ]] || suffix="-$build_id"
adapter="$cache_root/gui-bridge-environment$suffix.sh"
attestation="$cache_root/gui-bridge-attestation$suffix.json"
for path in "$adapter" "$attestation"; do
  [[ ! -e "$path" && ! -L "$path" ]] || { printf 'refusing to overwrite: %s\n' "$path" >&2; exit 2; }
done

python3 "$SCRIPT_DIR/dependencies/verify_sdk.py" --emsdk "$emsdk"
sdk_cache="$(realpath -e -- "$emsdk/upstream/emscripten/cache")"
umask 077
cp -a -- "$sdk_cache" "$bridge_em_cache"
set -o noclobber
{
  printf '#!/usr/bin/env bash\nset -euo pipefail\n'
  printf "source '%s' >/dev/null 2>&1\n" "$emsdk/emsdk_env.sh"
  printf "export EM_CACHE='%s'\n" "$bridge_em_cache"
  printf 'exec "$@"\n'
} > "$adapter"
set +o noclobber
chmod 700 -- "$adapter"

"$adapter" "$RUNTIME_DIR/build-bridge-staticlib.sh" --cache-root "$cache_root" --emsdk "$emsdk" \
  --rust-root "$rust_root" --sysroot "$sysroot" --jobs "$jobs" --build-id "$build_id"
python3 "$SCRIPT_DIR/write-bridge-attestation.py" \
  --archive "$cache_root/rust-target$suffix/wasm32-unknown-emscripten/release/libblr_browser_scene_bridge.a" \
  --receipt "$cache_root/bridge-staticlib-receipt$suffix.json" \
  --rust-root "$rust_root" --emsdk "$emsdk" --adapter "$adapter" \
  --bridge-em-cache "$bridge_em_cache" --output "$attestation"
