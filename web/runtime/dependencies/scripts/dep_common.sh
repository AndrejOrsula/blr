#!/usr/bin/env bash
# Shared helpers for cross-compiling Blender's dependencies to WASM.
# Sourced by every scripts/build_<dep>.sh. All libs are built static with the
# SAME ABI flags (pthreads + wasm-simd/SSE + exceptions) so they link together.
set -euo pipefail
RUNTIME_SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
RUNTIME_REPO_ROOT="$(cd "$RUNTIME_SCRIPT_DIR/../.." && pwd)"
# shellcheck source=web/runtime/path_guard.sh
source "$RUNTIME_SCRIPT_DIR/path_guard.sh"

ROOT="${BLR_RUNTIME_CACHE_ROOT:?set BLR_RUNTIME_CACHE_ROOT to a new, private directory outside the checkout}"
ROOT="$(blr_runtime_require_outside_checkout "$ROOT" cache-root "$RUNTIME_REPO_ROOT")"
EMSDK="${EMSDK:?set EMSDK to the exact pinned Emscripten SDK directory}"
[[ "$EMSDK" = /* ]] || { echo 'EMSDK must be absolute' >&2; exit 2; }
EMSDK="$(realpath -e -- "$EMSDK")"
[[ -f "$EMSDK/emsdk_env.sh" ]] || { echo 'EMSDK must name an absolute SDK directory containing emsdk_env.sh' >&2; exit 2; }
blr_runtime_require_disjoint "$ROOT" cache-root "$EMSDK" emsdk
SYSROOT="${BLR_RUNTIME_SYSROOT:-$ROOT/wasm-sysroot}"
[[ "$SYSROOT" = /* ]] || { echo 'BLR_RUNTIME_SYSROOT must be absolute' >&2; exit 2; }
SYSROOT="$(blr_runtime_canonical_path "$SYSROOT")"
case "$SYSROOT/" in "$ROOT/"*) ;; *) echo 'BLR_RUNTIME_SYSROOT must resolve inside the private cache root' >&2; exit 2;; esac
[[ "$SYSROOT" != "$ROOT" ]] || { echo 'BLR_RUNTIME_SYSROOT cannot be the cache root itself' >&2; exit 2; }
DEPS="$ROOT/dependencies"
blr_runtime_require_disjoint "$SYSROOT" sysroot "$DEPS" dependency-sources-and-builds
EM_CACHE="${EM_CACHE:-}"
[[ "$EM_CACHE" = /* && -d "$EM_CACHE" && -w "$EM_CACHE" ]] || { echo 'EM_CACHE must name an existing writable absolute directory' >&2; exit 2; }
EM_CACHE="$(realpath -e -- "$EM_CACHE")"
blr_runtime_require_disjoint "$ROOT" cache-root "$EM_CACHE" em-cache
blr_runtime_require_disjoint "$EMSDK" emsdk "$EM_CACHE" em-cache
# shellcheck source=web/runtime/activate-emsdk.sh
source "$RUNTIME_SCRIPT_DIR/activate-emsdk.sh"
blr_activate_emsdk "$EMSDK" "$EM_CACHE" >/dev/null
EMCC_VERSION="$(emcc --version | sed -n '1p')"
EXPECTED_EMCC_VERSION="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["emscripten"]["emcc_version"])' "$RUNTIME_SCRIPT_DIR/pins.json")"
[[ "$EMCC_VERSION" = "emcc (Emscripten gcc/clang-like replacement + linker emulating GNU ld) $EXPECTED_EMCC_VERSION" ]] || {
  emcc --version >&2
  printf 'expected pinned Emscripten SDK %s\n' "$EXPECTED_EMCC_VERSION" >&2
  exit 1
}
if [[ ! -e "$ROOT/.blr-runtime-cache-v1" ]]; then
  if [[ -n "$(find "$ROOT" -mindepth 1 -maxdepth 1 -print -quit 2>/dev/null)" ]]; then
    echo 'cache root is nonempty and lacks .blr-runtime-cache-v1 ownership marker' >&2
    exit 2
  fi
  mkdir -p "$ROOT"
  : > "$ROOT/.blr-runtime-cache-v1"
fi
EM_BIN="$EMSDK/upstream/emscripten"
export PATH="$EM_BIN:$PATH"

DL="$DEPS/downloads"
SRC="$DEPS/src"
BLD="$DEPS/build"
NPROC="${BLR_RUNTIME_JOBS:-4}"
[[ "$NPROC" =~ ^[1-4]$ ]] || { echo 'BLR_RUNTIME_JOBS must be between 1 and 4' >&2; exit 2; }

# ABI-critical flags (-pthread, -fexceptions) MUST match across all objects and
# the final Blender link. SIMD flags only affect codegen, not ABI, so they need
# not match. We deliberately omit -msse4.2 here: it makes emscripten define
# __SSE2__ etc., which pulls in x86 intrinsic headers (mmintrin.h / MMX) that
# emscripten does NOT emulate — breaking OpenEXR/OIIO. Deps fall back to scalar
# paths. Cycles' own kernels can opt into SSE separately at the Blender stage.
# -fexceptions (emscripten JS-based exceptions + setjmp/longjmp). NOT
# -fwasm-exceptions: native wasm SjLj corrupts the heap when Blender's Tint
# GLSL->WGSL ICE-recovery longjmp fires (some EEVEE shaders Tint can't translate).
# The GPU readback is deferred (copy-to-buffer + map after render), so it does not
# need JSPI/wasm-EH. Keep this identical across every object (deps + Blender).
WASM_CFLAGS="${WASM_CFLAGS:--O2 -pthread -msimd128 -fexceptions}"
WASM_CXXFLAGS="${WASM_CXXFLAGS:-$WASM_CFLAGS}"

# Keep the compiler's recorded source locations stable in archives. CMake parses
# these strings as command lines, so quote the old prefix here to preserve a
# cache root that contains spaces. The cache root owns dependency sources,
# builds, and the sysroot; do not map unverified toolchain roots.
dependency_path_remap_flag() {
  local escaped_root="${ROOT//\\/\\\\}"
  escaped_root="${escaped_root//\"/\\\"}"
  printf -- '-ffile-prefix-map="%s"=/blr-runtime' "$escaped_root"
}

DEPENDENCY_PATH_REMAP_FLAG="$(dependency_path_remap_flag)"
WASM_CFLAGS_WITH_PATH_REMAP="$WASM_CFLAGS $DEPENDENCY_PATH_REMAP_FLAG"
WASM_CXXFLAGS_WITH_PATH_REMAP="$WASM_CXXFLAGS $DEPENDENCY_PATH_REMAP_FLAG"

mkdir -p "$DL" "$SRC" "$BLD" "$SYSROOT"

# Write to stderr: fetch_extract returns its path on stdout via `echo`, so log
# output must not pollute that captured value.
log() { echo ">> [$(basename "${0%.sh}")] $*" >&2; }

# fetch_extract <url> <tarball-name> <expected-extracted-dirname>
fetch_extract() {
  local url="$1" file="$2" dir="$3"
  if [ ! -f "$DL/$file" ]; then
    log "downloading $file"
    curl -fL --retry 3 -o "$DL/$file.tmp" "$url"
    mv "$DL/$file.tmp" "$DL/$file"
  fi
  if [[ -d "$SRC/$dir" ]]; then
    echo "refusing to reuse extracted dependency source: $SRC/$dir; use a fresh cache root" >&2
    return 2
  fi
  # Verify the same source pins Blender records in versions.cmake.
  # Also retain SHA-256 locally for every downloaded archive.
  case "$file" in
    zlib-1.3.1.tar.gz)
      printf '%s  %s\n' 9855b6d802d7fe5b7bd5b196a2271655 "$DL/$file" | md5sum -c - >&2
      ;;
    libjpeg-turbo-2.1.3.tar.gz)
      printf '%s  %s\n' 627b980fad0573e08e4c3b80b290fc91 "$DL/$file" | md5sum -c - >&2
      ;;
    libpng-1.6.58.tar.xz)
      printf '%s  %s\n' 28eb403f51f0f7405249132cecfe82ea5c0ef97f1b32c5a65828814ae0d34775 "$DL/$file" | sha256sum -c - >&2
      ;;
    zstd-1.5.7.tar.gz)
      printf '%s  %s\n' eb33e51f49a15e023950cd7825ca74a4a2b43db8354825ac24fc1b7ee09e6fa3 "$DL/$file" | sha256sum -c - >&2
      ;;
    fmt-12.1.0.tar.gz)
      printf '%s  %s\n' ea7de4299689e12b6dddd392f9896f08fb0777ac7168897a244a6d6085043fea "$DL/$file" | sha256sum -c - >&2
      ;;
    eigen-8a1083e9bf41b91fdea6546681f806154efdc25a.tar.gz)
      printf '%s  %s\n' cc28a84fdec496c6777596350ea805519bf10f717d21044ae6ba3dd562183a26 "$DL/$file" | sha256sum -c - >&2
      ;;
    brotli-v1.0.10.tar.gz)
      printf '%s  %s\n' b517ebdb5266b963d28d6e639b973479874ec72086deb6ee4a2d639e1b13606b "$DL/$file" | sha256sum -c - >&2
      ;;
    freetype-2.13.3.tar.gz)
      printf '%s  %s\n' ac1f0b517f62bd40d50bc995faa5741d "$DL/$file" | md5sum -c - >&2
      ;;
    imath-3.2.2.tar.gz)
      printf '%s  %s\n' e29f25ce926ac53d8e0a52197299f61b "$DL/$file" | md5sum -c - >&2
      ;;
    libdeflate-v1.18.tar.gz)
      printf '%s  %s\n' a29d9dd653cbe03f2d5cd83972063f9e "$DL/$file" | md5sum -c - >&2
      ;;
    openexr-3.4.10.tar.gz)
      printf '%s  %s\n' 8926ba09c4e4cd21c7a0fa2d2b39fa82 "$DL/$file" | md5sum -c - >&2
      ;;
    openjph-0.33.0.tar.gz)
      printf '%s  %s\n' 3437f296ff8531b35558650b0ed7fde45cad39394329eef4064a3d4900cf101f "$DL/$file" | sha256sum -c - >&2
      ;;
    libexpat-R_2_7_5.tar.gz)
      printf '%s  %s\n' aecc4366ab1a5189d8f027c369305c9a "$DL/$file" | md5sum -c - >&2
      ;;
    yaml-cpp-0.8.0.tar.gz)
      printf '%s  %s\n' 1d2c7975edba60e995abe3c4af6480e5 "$DL/$file" | md5sum -c - >&2
      ;;
    pystring-v1.1.3.tar.gz)
      printf '%s  %s\n' f2c68786b359f5e4e62bed53bc4fb86d "$DL/$file" | md5sum -c - >&2
      ;;
    minizip-ng-4.2.2.tar.gz)
      printf '%s  %s\n' 18f641a533be10efe89a8429197ff662 "$DL/$file" | md5sum -c - >&2
      ;;
    OpenColorIO-2.5.0.tar.gz)
      printf '%s  %s\n' 41d6b62ac672ed333ebfdcc1108407e0 "$DL/$file" | md5sum -c - >&2
      ;;
    robinmap-v1.3.0.tar.gz)
      printf '%s  %s\n' a8424ad3b0affd4c57ed26f0f3d8a29604f0e1f2ef2089f497f614b1c94c7236 "$DL/$file" | sha256sum -c - >&2
      ;;
    OpenImageIO-v3.1.16.0.tar.gz)
      printf '%s  %s\n' 34e4f68d174c6768ce1d035d6f2f072f "$DL/$file" | md5sum -c - >&2
      ;;
    tiff-4.7.1.tar.gz)
      printf '%s  %s\n' f1044dd3b4466cc53464210148e08146 "$DL/$file" | md5sum -c - >&2
      ;;
    *)
      echo "no Blender source archive pin configured for $file" >&2
      return 2
      ;;
  esac
  case "$file" in
    zlib-1.3.1.tar.gz) expected_sha256=9a93b2b7dfdac77ceba5a558a580e74667dd6fede4585b91eefb60f03b72df23 ;;
    libjpeg-turbo-2.1.3.tar.gz) expected_sha256=dbda0c685942aa3ea908496592491e5ec8160d2cf1ec9d5fd5470e50768e7859 ;;
    libpng-1.6.58.tar.xz) expected_sha256=28eb403f51f0f7405249132cecfe82ea5c0ef97f1b32c5a65828814ae0d34775 ;;
    zstd-1.5.7.tar.gz) expected_sha256=eb33e51f49a15e023950cd7825ca74a4a2b43db8354825ac24fc1b7ee09e6fa3 ;;
    fmt-12.1.0.tar.gz) expected_sha256=ea7de4299689e12b6dddd392f9896f08fb0777ac7168897a244a6d6085043fea ;;
    eigen-8a1083e9bf41b91fdea6546681f806154efdc25a.tar.gz) expected_sha256=cc28a84fdec496c6777596350ea805519bf10f717d21044ae6ba3dd562183a26 ;;
    brotli-v1.0.10.tar.gz) expected_sha256=b517ebdb5266b963d28d6e639b973479874ec72086deb6ee4a2d639e1b13606b ;;
    freetype-2.13.3.tar.gz) expected_sha256=5c3a8e78f7b24c20b25b54ee575d6daa40007a5f4eea2845861c3409b3021747 ;;
    imath-3.2.2.tar.gz) expected_sha256=b4275d83fb95521510e389b8d13af10298ed5bed1c8e13efd961d91b1105e462 ;;
    libdeflate-v1.18.tar.gz) expected_sha256=225d982bcaf553221c76726358d2ea139bb34913180b20823c782cede060affd ;;
    openjph-0.33.0.tar.gz) expected_sha256=3437f296ff8531b35558650b0ed7fde45cad39394329eef4064a3d4900cf101f ;;
    openexr-3.4.10.tar.gz) expected_sha256=b61ae2d0fa4872c5f5fc45618f107945df37c0eba4853263091b949c513d3319 ;;
    libexpat-R_2_7_5.tar.gz) expected_sha256=7e23daf05f0ab028570d709ce48d724802baa6e4fbfa4db9b7cee3b72ee2062b ;;
    yaml-cpp-0.8.0.tar.gz) expected_sha256=fbe74bbdcee21d656715688706da3c8becfd946d92cd44705cc6098bb23b3a16 ;;
    pystring-v1.1.3.tar.gz) expected_sha256=358a56e756e701836b69a31c75d3d9d41c34d447cf7b3775bbd5620dcd3203d9 ;;
    minizip-ng-4.2.2.tar.gz) expected_sha256=71af7b9799856d8b03619df3949e9c1be9703f8de0795af71399ba283cb27aac ;;
    OpenColorIO-2.5.0.tar.gz) expected_sha256=124e2bfa8a9071959d6ddbb64ffbf78d3f6fe3c923ae23e96a6bbadde1af55b6 ;;
    robinmap-v1.3.0.tar.gz) expected_sha256=a8424ad3b0affd4c57ed26f0f3d8a29604f0e1f2ef2089f497f614b1c94c7236 ;;
    tiff-4.7.1.tar.gz) expected_sha256=f698d94f3103da8ca7438d84e0344e453fe0ba3b7486e04c5bf7a9a3fabe9b69 ;;
    OpenImageIO-v3.1.16.0.tar.gz) expected_sha256=5af7221be05bbe69d7ec4eb74b5656c6d15b8d1a332410d6af937b1df48647c0 ;;
    *) echo "no SHA-256 pin configured for $file" >&2; return 2 ;;
  esac
  printf '%s  %s\n' "$expected_sha256" "$DL/$file" | sha256sum -c - >&2
  printf '%s  %s\n' "$expected_sha256" "$file" >> "$ROOT/dependency-archive-sha256.txt"
  log "extracting $file"
  tar -C "$SRC" -xf "$DL/$file"
  echo "$SRC/$dir"
}

# em_cmake <srcdir> <builddir-name> [extra cmake -D args...]
# Configures + builds + installs a CMake project into $SYSROOT.
em_cmake() {
  local srcdir="$1" name="$2"; shift 2
  local b="$BLD/$name"
  case "$b/" in "$ROOT/dependencies/build/"*) ;; *) echo 'dependency build escaped the cache root' >&2; return 2;; esac
  [[ ! -e "$b" ]] || { echo "refusing to overwrite dependency build directory: $b" >&2; return 2; }
  emcmake cmake -S "$srcdir" -B "$b" -G "Unix Makefiles" \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
    -DCMAKE_INSTALL_PREFIX="$SYSROOT" \
    -DCMAKE_PREFIX_PATH="$SYSROOT" \
    -DCMAKE_FIND_ROOT_PATH="$SYSROOT" \
    -DCMAKE_FIND_ROOT_PATH_MODE_PACKAGE=BOTH \
    -DBUILD_SHARED_LIBS=OFF \
    -DCMAKE_C_FLAGS="$WASM_CFLAGS_WITH_PATH_REMAP" \
    -DCMAKE_CXX_FLAGS="$WASM_CXXFLAGS_WITH_PATH_REMAP" \
    "$@"
  cmake --build "$b" --parallel "$NPROC"
  cmake --install "$b"
  log "installed $name into $SYSROOT"
}
