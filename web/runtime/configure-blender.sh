#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
# shellcheck source=web/runtime/path_guard.sh
source "$SCRIPT_DIR/path_guard.sh"
# shellcheck source=web/runtime/activate-emsdk.sh
source "$SCRIPT_DIR/activate-emsdk.sh"
source_dir=""
build_dir=""
cache_root=""
emsdk=""
em_cache="${EM_CACHE:-}"
sysroot=""
python_native=""
rust_staticlib=""
bridge_receipt=""
python_native_receipt=""
rust_root=""
runtime_assets=""
host_shader_tool=""
reconfigure=0

usage() {
  cat <<'EOF'
Usage: configure-blender.sh --source-dir DIR --build-dir DIR --cache-root DIR --emsdk DIR --sysroot DIR
       --python-native FILE --python-native-receipt FILE --rust-root DIR --rust-staticlib FILE
       --bridge-receipt FILE --runtime-assets DIR --host-shader-tool FILE [--em-cache DIR] [--reconfigure]

All link inputs must be explicit. --em-cache selects an existing writable isolated Emscripten cache;
it may be omitted only when EM_CACHE already names that cache. There is no SDK-default fallback.
The build directory must be absent unless --reconfigure is set.
EOF
}
while (($#)); do
  case "$1" in
    --source-dir) source_dir="${2:?}"; shift 2 ;;
    --build-dir) build_dir="${2:?}"; shift 2 ;;
    --cache-root) cache_root="${2:?}"; shift 2 ;;
    --emsdk) emsdk="${2:?}"; shift 2 ;;
    --em-cache) em_cache="${2:?}"; shift 2 ;;
    --sysroot) sysroot="${2:?}"; shift 2 ;;
    --python-native) python_native="${2:?}"; shift 2 ;;
    --rust-staticlib) rust_staticlib="${2:?}"; shift 2 ;;
    --bridge-receipt) bridge_receipt="${2:?}"; shift 2 ;;
    --python-native-receipt) python_native_receipt="${2:?}"; shift 2 ;;
    --rust-root) rust_root="${2:?}"; shift 2 ;;
    --runtime-assets) runtime_assets="${2:?}"; shift 2 ;;
    --host-shader-tool) host_shader_tool="${2:?}"; shift 2 ;;
    --reconfigure) reconfigure=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done
for name in source_dir build_dir cache_root emsdk sysroot python_native python_native_receipt rust_root rust_staticlib bridge_receipt runtime_assets host_shader_tool; do
  [[ -n "${!name}" ]] || { usage >&2; exit 2; }
done
[[ -n "$em_cache" ]] || {
  echo 'an isolated Emscripten cache is required; pass --em-cache DIR or set EM_CACHE' >&2
  exit 2
}
for name in source_dir build_dir cache_root emsdk sysroot python_native python_native_receipt rust_root rust_staticlib bridge_receipt runtime_assets host_shader_tool; do
  [[ "${!name}" = /* ]] || { printf '%s must be absolute\n' "$name" >&2; exit 2; }
done
build_dir="$(blr_runtime_require_outside_checkout "$build_dir" build-dir "$REPO_ROOT")"
cache_root="$(realpath -e -- "$cache_root")"
[[ -f "$cache_root/.blr-runtime-cache-v1" ]] || { echo 'cache-root lacks its private ownership marker' >&2; exit 2; }
source_dir="$(blr_runtime_require_outside_checkout "$source_dir" source-dir "$REPO_ROOT")"
if (( reconfigure )); then
  [[ -f "$build_dir/CMakeCache.txt" && -f "$build_dir/Makefile" ]] || { echo '--reconfigure requires an existing CMake build tree' >&2; exit 2; }
  configured_source="$(sed -n 's/^CMAKE_HOME_DIRECTORY:INTERNAL=//p' "$build_dir/CMakeCache.txt")"
  [[ -n "$configured_source" && "$(realpath -e -- "$configured_source")" = "$source_dir" ]] || {
    echo '--reconfigure source does not match the existing CMake build tree' >&2
    exit 2
  }
else
  [[ ! -e "$build_dir" ]] || { echo 'build-dir must not already exist; use --reconfigure for its existing CMake tree' >&2; exit 2; }
fi
emsdk="$(realpath -e -- "$emsdk")"
if [[ -n "$em_cache" ]]; then
  [[ "$em_cache" = /* ]] || { echo 'em-cache must be an absolute path' >&2; exit 2; }
  [[ -d "$em_cache" && -w "$em_cache" ]] || { echo 'em-cache must be an existing writable directory' >&2; exit 2; }
  em_cache="$(realpath -e -- "$em_cache")"
fi
sysroot="$(realpath -e -- "$sysroot")"
python_native="$(realpath -e -- "$python_native")"
python_native_receipt="$(realpath -e -- "$python_native_receipt")"
rust_staticlib="$(realpath -e -- "$rust_staticlib")"
bridge_receipt="$(realpath -e -- "$bridge_receipt")"
rust_root="$(realpath -e -- "$rust_root")"
runtime_assets="$(realpath -e -- "$runtime_assets")"
host_shader_tool="$(realpath -e -- "$host_shader_tool")"
for input in "$source_dir" "$cache_root" "$emsdk" "$sysroot" "$python_native" "$python_native_receipt" "$rust_root" "$rust_staticlib" "$bridge_receipt" "$runtime_assets" "$host_shader_tool"; do
  blr_runtime_require_disjoint "$build_dir" build-dir "$input" input-root
done
if [[ -n "$em_cache" ]]; then
  for input in "$source_dir" "$build_dir" "$cache_root" "$emsdk" "$sysroot" "$python_native" "$python_native_receipt" "$rust_root" "$rust_staticlib" "$bridge_receipt" "$runtime_assets" "$host_shader_tool"; do
    blr_runtime_require_disjoint "$em_cache" em-cache "$input" build-input
  done
fi
[[ -f "$source_dir/CMakeLists.txt" && -f "$source_dir/.git/HEAD" ]] || { echo 'source-dir must be the pinned git checkout' >&2; exit 2; }
[[ -f "$emsdk/emsdk_env.sh" ]] || { echo 'emsdk path is invalid' >&2; exit 2; }
[[ -f "$sysroot/lib/libpython3.13.a" && -f "$sysroot/lib/libexpat.a" ]] || { echo 'sysroot is missing the pinned CPython or Expat archive' >&2; exit 2; }
[[ -f "$python_native" && -x "$python_native" ]] || { echo 'python-native is not executable' >&2; exit 2; }
[[ -f "$rust_staticlib" && -d "$runtime_assets" && -f "$(dirname "$runtime_assets")/MANIFEST.json" && -x "$host_shader_tool" ]] || { echo 'a required runtime link input is missing' >&2; exit 2; }

expected_revision="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["blender"]["revision"])' "$SCRIPT_DIR/pins.json")"
actual_revision="$(git -C "$source_dir" rev-parse HEAD)"
[[ "$actual_revision" = "$expected_revision" ]] || { echo "unexpected Blender revision: $actual_revision" >&2; exit 1; }
"$SCRIPT_DIR/verify-patched-source.sh" "$source_dir"
verification_name=runtime-dependency-verification.json
configure_suffix=""
if (( reconfigure )); then
  verification_name=runtime-dependency-verification-reconfigure.json
  configure_suffix=-reconfigure
fi
verification_receipt="$cache_root/$verification_name"
[[ ! -e "$verification_receipt" ]] || { echo "verification receipt already exists: $verification_receipt" >&2; exit 2; }
"$SCRIPT_DIR/verify-dependencies.sh" \
  --cache-root "$cache_root" --emsdk "$emsdk" --rust-root "$rust_root" \
  --sysroot "$sysroot" --python-native "$python_native" \
  --python-native-receipt "$python_native_receipt" \
  --runtime-assets "$runtime_assets" --blender-source "$source_dir" \
  --rust-staticlib "$rust_staticlib" --bridge-receipt "$bridge_receipt" \
  --host-shader-tool "$host_shader_tool" \
  --host-shader-receipt "$host_shader_tool.receipt.json" \
  --receipt "$verification_receipt"
"$python_native" - "$SCRIPT_DIR/pins.json" <<'PY'
import json
import sys
import sysconfig

with open(sys.argv[1], encoding="utf-8") as stream:
    expected = json.load(stream)["cpython"]["version"]
assert sys.version.split()[0] == expected, (sys.version, expected)
assert sysconfig.get_config_var("Py_ENABLE_SHARED") in (0, None)
print(f"CPYTHON_NATIVE_OK {sys.version.split()[0]}")
PY

blr_activate_emsdk "$emsdk" "$em_cache"
effective_em_cache="$BLR_EFFECTIVE_EM_CACHE"
for input in "$source_dir" "$build_dir" "$cache_root" "$sysroot" "$python_native" "$python_native_receipt" "$rust_root" "$rust_staticlib" "$bridge_receipt" "$runtime_assets" "$host_shader_tool"; do
  blr_runtime_require_disjoint "$effective_em_cache" effective-em-cache "$input" build-input
done
if [[ -n "$em_cache" ]]; then
  blr_runtime_require_disjoint "$effective_em_cache" effective-em-cache "$emsdk" emsdk
fi
expected_emcc_version="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["emscripten"]["emcc_version"])' "$SCRIPT_DIR/pins.json")"
actual_emcc_version="$(emcc --version | head -n 1)"
[[ "$actual_emcc_version" = "emcc (Emscripten gcc/clang-like replacement + linker emulating GNU ld) $expected_emcc_version" ]] || {
  printf 'expected pinned Emscripten %s; got %s\n' "$expected_emcc_version" "$actual_emcc_version" >&2
  exit 1
}
node_install_path="$(python3 -c 'import json,sys; version=json.load(open(sys.argv[1]))["emscripten"]["node_version"]; print("node/" + version.removeprefix(chr(118)) + "_64bit")' "$SCRIPT_DIR/pins.json")"
node="$emsdk/$node_install_path/bin/node"
[[ -x "$node" ]] || { echo 'pinned Emscripten Node is missing' >&2; exit 1; }
if (( reconfigure )); then
  python3 "$SCRIPT_DIR/reconfigure-sysroot-cache.py" \
    --cache "$build_dir/CMakeCache.txt" --sysroot "$sysroot"
fi
mkdir -p "$(dirname "$build_dir")"
log="$(dirname "$build_dir")/configure$configure_suffix.log"
recipe_fingerprint="$(python3 "$SCRIPT_DIR/recipe_identity.py" fingerprint headless "$SCRIPT_DIR")" || {
  echo 'failed to fingerprint headless recipe inputs' >&2
  exit 2
}
if PATH="$(dirname -- "$node"):$PATH" cmake \
  -S "$source_dir" \
  -B "$build_dir" \
  -G 'Unix Makefiles' \
  -C "$SCRIPT_DIR/blender-wasm-headless.cmake" \
  -DCMAKE_TOOLCHAIN_FILE="$emsdk/upstream/emscripten/cmake/Modules/Platform/Emscripten.cmake" \
  -DCMAKE_CROSSCOMPILING_EMULATOR:FILEPATH="$node" \
  -DNODE_JS_EXECUTABLE:FILEPATH="$node" \
  -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_PREFIX_PATH="$sysroot" \
  -DCMAKE_FIND_ROOT_PATH="$sysroot" \
  -DCMAKE_FIND_ROOT_PATH_MODE_LIBRARY=ONLY \
  -DCMAKE_FIND_ROOT_PATH_MODE_INCLUDE=ONLY \
  -DCMAKE_FIND_ROOT_PATH_MODE_PACKAGE=ONLY \
  -DCMAKE_C_FLAGS='-pthread -fexceptions -msimd128 -msse4.2' \
  -DCMAKE_CXX_FLAGS='-pthread -fexceptions -msimd128 -msse4.2' \
  -DCMAKE_EXE_LINKER_FLAGS='-pthread -fexceptions -sERROR_ON_UNDEFINED_SYMBOLS=1 -sEXIT_RUNTIME=1 -sINCOMING_MODULE_JS_API=arguments,locateFile,onAbort,onExit,onRuntimeInitialized,preRun,print,printErr,wasmBinary' \
  -DPYTHON_EXECUTABLE="$python_native" \
  -DPYTHON_INCLUDE_DIR="$sysroot/include/python3.13" \
  -DPYTHON_INCLUDE_CONFIG_DIR:PATH="$sysroot/include/python3.13" \
  -DPYTHON_LIBRARY="$sysroot/lib/libpython3.13.a" \
  -DPYTHON_LIBPATH="$sysroot/lib" \
  -DPYTHON_VERSION=3.13 \
  -DPYTHON_SITE_PACKAGES="$sysroot/lib/python3.13/site-packages" \
  -DBLENDER_HOST_SHADER_TOOL:FILEPATH="$host_shader_tool" \
  -DBLR_BROWSER_PROBE_ARCHIVE="$rust_staticlib" \
  -DBLR_BROWSER_RUNTIME_ASSETS_DIR="$runtime_assets" \
  -DBLR_RUNTIME_CACHE_ROOT:PATH="$cache_root" \
  -DBLR_RUNTIME_RUST_ROOT:PATH="$rust_root" \
  -DBLR_RUNTIME_BRIDGE_RECEIPT:FILEPATH="$bridge_receipt" \
  -DBLR_RUNTIME_PYTHON_NATIVE_RECEIPT:FILEPATH="$python_native_receipt" \
  -DBLR_RUNTIME_EM_CACHE:PATH="$effective_em_cache" \
  -DBLR_RUNTIME_RECIPE_FINGERPRINT_SHA256:INTERNAL="$recipe_fingerprint" \
  -DBLR_RUNTIME_VERIFICATION_RECEIPT:FILEPATH="$verification_receipt" \
  -DCMAKE_INSTALL_PREFIX="$build_dir/install" \
  > "$log" 2>&1; then
  printf 'BLENDER_CONFIGURE_OK source=%s build=%s\n' "$actual_revision" "$build_dir"
else
  rc=$?
  tail -n 80 "$log" >&2
  exit "$rc"
fi
