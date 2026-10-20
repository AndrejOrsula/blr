#!/usr/bin/env bash
set -euo pipefail
unset BASH_ENV ENV CDPATH

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$SCRIPT_DIR/path-remap-flags.sh"
fixture_root="$(mktemp -d "/tmp/blr-cpython-remap-fixture.XXXXXXXX")"
trap 'rm -rf -- "$fixture_root"' EXIT

parent="$fixture_root/cache with spaces"
child="$parent/python source"
em_cache="$fixture_root/emscripten-cache"
encoded="$(blr_cpython_path_remap_flags \
  "$parent" /build/cache \
  "$child" /build/source \
  "$em_cache" /toolchain/em-cache)"
eval "set -- $encoded"
# Clang applies the last matching map, so the nested root follows its parent.
[[ $# -eq 6 ]]
[[ "$1" = "-ffile-prefix-map=$parent=/build/cache" ]]
[[ "$2" = "-fmacro-prefix-map=$parent=/build/cache" ]]
[[ "$3" = "-ffile-prefix-map=$child=/build/source" ]]
[[ "$4" = "-fmacro-prefix-map=$child=/build/source" ]]
[[ "$5" = "-ffile-prefix-map=$em_cache=/toolchain/em-cache" ]]
[[ "$6" = "-fmacro-prefix-map=$em_cache=/toolchain/em-cache" ]]

if blr_cpython_path_remap_flags "$child" /build/source "$parent" /build/cache \
  >"$fixture_root/nested-first.out" 2>&1; then
  echo 'nested root before its parent was accepted' >&2
  exit 1
fi
grep -Fq 'must precede the roots nested inside it' "$fixture_root/nested-first.out"
if blr_cpython_path_remap_flags "$child" >"$fixture_root/odd.out" 2>&1; then
  echo 'incomplete path remap pair was accepted' >&2
  exit 1
fi
if blr_cpython_path_remap_flags relative /build/source >"$fixture_root/relative.out" 2>&1; then
  echo 'relative physical root was accepted' >&2
  exit 1
fi

echo 'CPYTHON_PATH_REMAP_FLAGS_FIXTURE_OK args=6 spaces=preserved overlap=parent-first em-cache=remapped negatives=3'
