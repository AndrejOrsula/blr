#!/usr/bin/env bash
# OpenJPH 0.33.0 → wasm-sysroot (current upstream, pthread-safe initialization).
# OpenEXR 3.4.10 consumes this external target and exports it as a package
# dependency for downstream find_package(OpenEXR) users. OpenJPH's CMake takes
# the Emscripten wasm SIMD path without x86 intrinsics.
set -euo pipefail
source "$(dirname "$0")/dep_common.sh"
src=$(fetch_extract "https://github.com/aous72/OpenJPH/archive/refs/tags/0.33.0.tar.gz" \
  "openjph-0.33.0.tar.gz" "OpenJPH-0.33.0")
em_cmake "$src" openjph -DOJPH_BUILD_EXECUTABLES=OFF -DOJPH_BUILD_TESTS=OFF \
  -DOJPH_ENABLE_TIFF_SUPPORT=OFF
log "done"
