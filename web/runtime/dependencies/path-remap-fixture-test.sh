#!/usr/bin/env bash
set -euo pipefail
umask 077

RUNTIME_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
FIXTURE_PARENT="$(mktemp -d "${TMPDIR:-/tmp}/blr dependency path remap.XXXXXXXX")"
trap 'rm -rf -- "$FIXTURE_PARENT"' EXIT

mkdir -p "$FIXTURE_PARENT/em-cache"
export BLR_RUNTIME_CACHE_ROOT="$FIXTURE_PARENT/cache root"
export BLR_RUNTIME_SYSROOT="$BLR_RUNTIME_CACHE_ROOT/wasm-sysroot"
export EM_CACHE="$FIXTURE_PARENT/em-cache"
export WASM_CFLAGS='-O2 -DKEEP_DEP_C_FLAG=1'
export WASM_CXXFLAGS='-O3 -DKEEP_DEP_CXX_FLAG=1'

# Source the real setup and flag construction used by all ordinary CMake deps.
source "$RUNTIME_ROOT/dependencies/scripts/dep_common.sh"

[[ "$WASM_CFLAGS_WITH_PATH_REMAP" == "$WASM_CFLAGS $DEPENDENCY_PATH_REMAP_FLAG" ]]
[[ "$WASM_CXXFLAGS_WITH_PATH_REMAP" == "$WASM_CXXFLAGS $DEPENDENCY_PATH_REMAP_FLAG" ]]
[[ "$DEPENDENCY_PATH_REMAP_FLAG" == *'cache root'* ]]
[[ "${DEPENDENCY_PATH_REMAP_FLAG#*\"}" != "$DEPENDENCY_PATH_REMAP_FLAG" ]]
[[ "${DEPENDENCY_PATH_REMAP_FLAG%\"*}" != "$DEPENDENCY_PATH_REMAP_FLAG" ]]
[[ "$DEPENDENCY_PATH_REMAP_FLAG" == *'=/blr-runtime' ]]

cat > "$ROOT/dependencies/src/path-remap.c" <<'EOF'
#ifndef KEEP_DEP_C_FLAG
#error inherited C flags were lost
#endif
const char *source_path = __FILE__;
int c_flag_probe(void) { return source_path[0] == '/'; }
EOF
cat > "$ROOT/dependencies/src/path-remap.cpp" <<'EOF'
#ifndef KEEP_DEP_CXX_FLAG
#error inherited C++ flags were lost
#endif
extern "C" int c_flag_probe(void);
const char *source_path_cpp = __FILE__;
int main() { return c_flag_probe() && source_path_cpp[0] == '/' ? 0 : 1; }
EOF

cat > "$ROOT/dependencies/src/CMakeLists.txt" <<'EOF'
cmake_minimum_required(VERSION 3.16)
project(dependency_path_remap_fixture LANGUAGES C CXX)
add_executable(path_remap_fixture path-remap.c path-remap.cpp)
EOF
emcmake cmake -S "$ROOT/dependencies/src" -B "$BLD/path-remap-fixture" \
  -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_C_FLAGS="$WASM_CFLAGS_WITH_PATH_REMAP" \
  -DCMAKE_CXX_FLAGS="$WASM_CXXFLAGS_WITH_PATH_REMAP"
cmake --build "$BLD/path-remap-fixture" --parallel 1

strings "$BLD/path-remap-fixture/path_remap_fixture.wasm" > "$FIXTURE_PARENT/wasm.strings"
grep -Fq '/blr-runtime/dependencies/src/path-remap.c' "$FIXTURE_PARENT/wasm.strings"
grep -Fq '/blr-runtime/dependencies/src/path-remap.cpp' "$FIXTURE_PARENT/wasm.strings"
if grep -Fq "$ROOT" "$FIXTURE_PARENT/wasm.strings"; then
  echo 'private dependency cache path survived compiler macro expansion' >&2
  exit 1
fi

echo 'dependency path-remap fixture passed (C, C++, cache path with spaces, inherited flags)'
