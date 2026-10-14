#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$SCRIPT_DIR/path-remap-flags.sh"
fixture_root="$(mktemp -d "/tmp/blr-cpython-remap-fixture.XXXXXXXX")"
trap 'rm -rf -- "$fixture_root"' EXIT

parent="$fixture_root/cache with spaces"
child="$parent/python source"
em_cache="$fixture_root/emscripten-cache"
encoded="$(blr_cpython_path_remap_flags \
  "$child" /build/source \
  "$parent" /build/cache \
  "$em_cache" /toolchain/em-cache)"
eval "set -- $encoded"
[[ $# -eq 6 ]]
[[ "$1" = "-ffile-prefix-map=$child=/build/source" ]]
[[ "$2" = "-fmacro-prefix-map=$child=/build/source" ]]
[[ "$3" = "-ffile-prefix-map=$parent=/build/cache" ]]
[[ "$4" = "-fmacro-prefix-map=$parent=/build/cache" ]]
[[ "$5" = "-ffile-prefix-map=$em_cache=/toolchain/em-cache" ]]
[[ "$6" = "-fmacro-prefix-map=$em_cache=/toolchain/em-cache" ]]

if blr_cpython_path_remap_flags "$child" >"$fixture_root/odd.out" 2>&1; then
  echo 'incomplete path remap pair was accepted' >&2
  exit 1
fi
if blr_cpython_path_remap_flags relative /build/source >"$fixture_root/relative.out" 2>&1; then
  echo 'relative physical root was accepted' >&2
  exit 1
fi

echo 'CPYTHON_PATH_REMAP_FLAGS_FIXTURE_OK args=6 spaces=preserved overlap=ordered em-cache=remapped negatives=2'
