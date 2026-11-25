#!/usr/bin/env bash
set -euo pipefail
umask 077

usage() { printf 'Usage: %s --dependencies-root ABSOLUTE_DIR --emsdk ABSOLUTE_DIR [--jobs 1..4]\n' "$0" >&2; }
ROOT=""; EMSDK=""; JOBS=4
while (($#)); do
  case "$1" in
    --dependencies-root) (($# >= 2)) || { usage; exit 2; }; ROOT="$2"; shift 2 ;;
    --emsdk) (($# >= 2)) || { usage; exit 2; }; EMSDK="$2"; shift 2 ;;
    --jobs) (($# >= 2)) || { usage; exit 2; }; JOBS="$2"; shift 2 ;;
    *) usage; exit 2 ;;
  esac
done
[[ "$ROOT" = /* && "$EMSDK" = /* && "$JOBS" =~ ^[1-4]$ ]] || { usage; exit 2; }
HERE="$(cd "$(dirname "$0")" && pwd -P)"
CHECKOUT="$(cd "$HERE/../../../.." && pwd -P)"
source "$HERE/../../path_guard.sh"
ROOT="$(blr_runtime_require_outside_checkout "$ROOT" dependencies-root "$CHECKOUT")"
EMSDK="$(realpath -e -- "$EMSDK")"
[[ "$ROOT$EMSDK" != *';'* && "$ROOT$EMSDK" != *$'\n'* ]] || {
  printf 'dependencies-root and emsdk paths cannot contain semicolons or newlines\n' >&2; exit 2;
}
blr_runtime_require_disjoint "$ROOT" dependencies-root "$EMSDK" emsdk
[[ -f "$ROOT/.blr-shader-dependencies-owned-v1" ]] || { printf 'not an acquired owned dependency root: %s\n' "$ROOT" >&2; exit 2; }
[[ "$(cat "$ROOT/.blr-shader-dependencies-owned-v1")" = blr-gui-shader-dependencies-v1 ]] || { printf 'invalid dependency root marker\n' >&2; exit 2; }
[[ -f "$ROOT/acquisition.json" ]] || { printf 'missing acquisition receipt\n' >&2; exit 2; }
for path in "$ROOT/EM_CACHE" "$ROOT/tint/deps/build/tint" "$ROOT/shaderc-unified/build" "$ROOT/shaderc-unified/sysroot" "$ROOT/logs" "$ROOT/probes" "$ROOT/tint/receipt.json" "$ROOT/shaderc-unified/receipt.json"; do
  [[ ! -e "$path" && ! -L "$path" ]] || { printf 'refusing pre-existing build output: %s\n' "$path" >&2; exit 2; }
done

PINS="$HERE/pins.json"
python3 "$HERE/verify_acquisition.py" --root "$ROOT" --recipe "$HERE"
python3 "$HERE/verify_sdk.py" --emsdk "$EMSDK"
[[ "$(git -C "$EMSDK" rev-parse HEAD)" = "$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1]))["toolchain"]["emsdk_source_commit"])' "$PINS")" ]] || { printf 'emsdk commit differs from exact pins\n' >&2; exit 1; }

unset EM_CACHE
# Activate the exact pinned SDK before selecting the recipe-owned writable cache.
# shellcheck disable=SC1091
# shellcheck source=/dev/null
source "$EMSDK/emsdk_env.sh" >/dev/null
export EM_CONFIG="$EMSDK/.emscripten"
SDK_CACHE="$(em-config CACHE)"
SDK_CACHE="$(realpath -e -- "$SDK_CACHE")"
case "$SDK_CACHE/" in "$EMSDK/"*) ;; *) printf 'resolved SDK cache is outside the selected emsdk tree\n' >&2; exit 1 ;; esac
cp -a -- "$SDK_CACHE" "$ROOT/EM_CACHE"
export EM_CACHE="$ROOT/EM_CACHE"
SELECTED_CACHE="$(realpath -e -- "$(em-config CACHE)")"
[[ "$SELECTED_CACHE" = "$(realpath -e -- "$EM_CACHE")" ]] || { printf 'Emscripten did not select the private EM_CACHE\n' >&2; exit 1; }
EMCC_VERSION="$(emcc --version | head -n 1)"
NODE_VERSION_PIN="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["toolchain"]["node_version"])' "$PINS")"
NODE="$EMSDK/node/${NODE_VERSION_PIN#v}_64bit/bin/node"
NODE_VERSION="$("$NODE" --version)"
CMAKE_VERSION="$(cmake --version | head -n 1 | awk '{print $3}')"
EMCC_VERSION_PIN="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["toolchain"]["emcc_version"])' "$PINS")"
[[ "$EMCC_VERSION" == *"$EMCC_VERSION_PIN"* ]] || { printf 'emcc version differs from exact pins: %s\n' "$EMCC_VERSION" >&2; exit 1; }
[[ "$NODE_VERSION" = "$NODE_VERSION_PIN" && "$CMAKE_VERSION" = 3.22.1 ]] || { printf 'Node or CMake version differs from exact pins\n' >&2; exit 1; }
# CMake's FindPython takes the first versioned interpreter name on PATH, so an unrelated older
# interpreter can capture Dawn's generators; pass the system interpreter to every configure.
PYTHON=/usr/bin/python3
[[ -x "$PYTHON" ]] || { printf 'system Python is not executable: %s\n' "$PYTHON" >&2; exit 1; }
PYTHON_VERSION="$("$PYTHON" -c 'import platform; print(platform.python_version())')"
mkdir -m 700 -- "$ROOT/logs" "$ROOT/probes"
printf 'sdk_cache=%s\nprivate_em_cache=%s\nem_config_cache=%s\nemcc=%s\nnode=%s\ncmake=%s\npython=%s %s\n' \
  "$SDK_CACHE" "$EM_CACHE" "$SELECTED_CACHE" "$EMCC_VERSION" "$NODE_VERSION" "$CMAKE_VERSION" \
  "$PYTHON" "$PYTHON_VERSION" \
  > "$ROOT/logs/em-cache-selection.txt"
cp -- "$HERE/shaderc_to_tint.cc" "$ROOT/probes/shaderc_to_tint.cc"

DAWN="$ROOT/tint/deps/src/dawn"
TINT_BUILD="$ROOT/tint/deps/build/tint"
SPVH="$DAWN/third_party/spirv-headers/src"
SPVT="$DAWN/third_party/spirv-tools/src"
SPIRV_BUILD="$TINT_BUILD/third_party/spirv-tools"
cmake_quote_path() {
  local escaped_path="${1//\\/\\\\}"
  escaped_path="${escaped_path//\"/\\\"}"
  printf '"%s"' "$escaped_path"
}
EXTRA_INC="-I$(cmake_quote_path "$SPVH/include") -I$(cmake_quote_path "$SPVH/include/spirv/unified1") -I$(cmake_quote_path "$SPVT") -I$(cmake_quote_path "$SPVT/include") -I$(cmake_quote_path "$SPIRV_BUILD")"
dependency_path_remap_flag() {
  printf -- '-ffile-prefix-map=%s=/blr-shader-dependencies' "$(cmake_quote_path "$ROOT")"
}
TINT_PATH_REMAP_FLAG="$(dependency_path_remap_flag)"
WASM_C_FLAGS="-O2 -pthread -msimd128 -Wno-error -Wno-deprecated-pragma $TINT_PATH_REMAP_FLAG $EXTRA_INC"
WASM_CXX_FLAGS="-O2 -pthread -msimd128 -fexceptions -fno-exceptions -fno-rtti -Wno-error -Wno-error=counter-extension -Wno-deprecated-pragma $TINT_PATH_REMAP_FLAG $EXTRA_INC"
NODE_EMULATOR="$NODE"

cmake -S "$DAWN" -B "$TINT_BUILD" -G "Unix Makefiles" \
  -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$ROOT/tint/wasm-sysroot" \
  -DCMAKE_TOOLCHAIN_FILE="$EMSDK/upstream/emscripten/cmake/Modules/Platform/Emscripten.cmake" \
  -DCMAKE_CROSSCOMPILING_EMULATOR="$NODE_EMULATOR" \
  -DPython3_EXECUTABLE="$PYTHON" -DPython_EXECUTABLE="$PYTHON" \
  -DCMAKE_C_FLAGS="$WASM_C_FLAGS" -DCMAKE_CXX_FLAGS="$WASM_CXX_FLAGS" \
  -DBUILD_SHARED_LIBS=OFF -DDAWN_ENABLE_INSTALL=OFF \
  -DDAWN_BUILD_SAMPLES=OFF -DDAWN_BUILD_TESTS=OFF -DDAWN_BUILD_BENCHMARKS=OFF \
  -DDAWN_BUILD_FUZZERS=OFF -DDAWN_BUILD_NODE_BINDINGS=OFF \
  -DDAWN_ENABLE_RTTI=OFF -DDAWN_ENABLE_SPIRV_VALIDATION=OFF \
  -DDAWN_ENABLE_D3D12=OFF -DDAWN_ENABLE_METAL=OFF -DDAWN_ENABLE_VULKAN=OFF \
  -DDAWN_ENABLE_OPENGLES=OFF -DDAWN_ENABLE_DESKTOP_GL=OFF -DDAWN_ENABLE_NULL=OFF \
  -DDAWN_USE_GLFW=OFF -DDAWN_SPIRV_HEADERS_DIR="$SPVH" -DDAWN_SPIRV_TOOLS_DIR="$SPVT" \
  -DTINT_BUILD_TESTS=OFF -DTINT_BUILD_CMD_TOOLS=OFF -DTINT_BUILD_IR_BINARY=OFF \
  -DTINT_BUILD_SPV_READER=ON -DTINT_BUILD_WGSL_WRITER=ON \
  -DTINT_BUILD_WGSL_READER=OFF -DTINT_BUILD_SPV_WRITER=OFF \
  -DTINT_BUILD_GLSL_WRITER=OFF -DTINT_BUILD_GLSL_VALIDATOR=OFF \
  -DTINT_BUILD_HLSL_WRITER=OFF -DTINT_BUILD_MSL_WRITER=OFF -DTINT_BUILD_BENCHMARKS=OFF \
  > "$ROOT/logs/tint-configure.log" 2>&1

GRAMMAR="$SPVH/include/spirv/unified1"
"$PYTHON" "$SPVT/utils/ggt.py" \
  --core-tables-body-output="$SPVT/source/core_tables_body.inc" \
  --core-tables-header-output="$SPVT/source/core_tables_header.inc" \
  --spirv-core-grammar="$GRAMMAR/spirv.core.grammar.json" \
  --extinst=,"$GRAMMAR/extinst.glsl.std.450.grammar.json" \
  --extinst=,"$GRAMMAR/extinst.opencl.std.100.grammar.json" \
  --extinst=CLDEBUG100_,"$GRAMMAR/extinst.opencl.debuginfo.100.grammar.json" \
  --extinst=SHDEBUG100_,"$GRAMMAR/extinst.nonsemantic.shader.debuginfo.100.grammar.json" \
  --extinst=,"$GRAMMAR/extinst.spv-amd-shader-explicit-vertex-parameter.grammar.json" \
  --extinst=,"$GRAMMAR/extinst.spv-amd-shader-trinary-minmax.grammar.json" \
  --extinst=,"$GRAMMAR/extinst.spv-amd-gcn-shader.grammar.json" \
  --extinst=,"$GRAMMAR/extinst.spv-amd-shader-ballot.grammar.json" \
  --extinst=,"$GRAMMAR/extinst.debuginfo.grammar.json" \
  --extinst=,"$GRAMMAR/extinst.nonsemantic.clspvreflection.grammar.json" \
  --extinst=,"$GRAMMAR/extinst.nonsemantic.vkspreflection.grammar.json" \
  --extinst=TOSA_,"$GRAMMAR/extinst.tosa.001000.1.grammar.json" \
  --extinst=,"$GRAMMAR/extinst.arm.motion-engine.100.grammar.json" \
  > "$ROOT/logs/spirv-grammar.log" 2>&1
# Build only the Tint archives consumed by the verified 63-archive closure.
# Dawn's all target also compiles its unrelated Emscripten WebGPU port target.
cmake --build "$TINT_BUILD" --target tint_api tint_lang_spirv_reader tint_lang_wgsl_writer \
  tint_cmd_common tint_cmd_fuzz_ir_helpers \
  --parallel "$JOBS" > "$ROOT/logs/tint-build-libraries.log" 2>&1

SHADERC_SOURCE="$ROOT/shaderc-unified/source/shaderc"
SHADERC_BUILD="$ROOT/shaderc-unified/build"
SHADERC_SYSROOT="$ROOT/shaderc-unified/sysroot"
SHADERC_FLAGS="-O2 -pthread -msimd128 -fexceptions -fno-exceptions -fno-rtti"
emcmake cmake -S "$SHADERC_SOURCE" -B "$SHADERC_BUILD" -G "Unix Makefiles" \
  -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$SHADERC_SYSROOT" \
  -DCMAKE_C_FLAGS="-O2 -pthread -msimd128" -DCMAKE_CXX_FLAGS="$SHADERC_FLAGS" \
  -DCMAKE_EXE_LINKER_FLAGS="-pthread -msimd128" \
  -DBLR_GUI_DAWN_SOURCE="$DAWN" -DBLR_GUI_TINT_BUILD="$TINT_BUILD" \
  -DPython3_EXECUTABLE="$PYTHON" -DPython_EXECUTABLE="$PYTHON" \
  -DSHADERC_SKIP_TESTS=ON -DSHADERC_SKIP_EXAMPLES=ON -DSHADERC_SKIP_COPYRIGHT_CHECK=ON \
  -DSHADERC_SKIP_INSTALL=OFF -DENABLE_GLSLANG_BINARIES=OFF -DGLSLANG_TESTS=OFF \
  -DENABLE_PCH=OFF -DENABLE_HLSL=ON -DENABLE_OPT=ON -DENABLE_RTTI=OFF -DENABLE_EXCEPTIONS=OFF \
  > "$ROOT/logs/shaderc-configure.log" 2>&1
cmake --build "$SHADERC_BUILD" --target shaderc shaderc_util --parallel "$JOBS" \
  > "$ROOT/logs/shaderc-build-targets.log" 2>&1
[[ ! -e "$SHADERC_BUILD/libshaderc/libshaderc_combined.a" ]] || {
  printf 'shaderc_combined was unexpectedly built; it is forbidden in this closure\n' >&2; exit 1;
}
mkdir -m 700 -- "$SHADERC_SYSROOT"
mkdir -m 700 -- "$SHADERC_SYSROOT/lib" "$SHADERC_SYSROOT/include"
cp -- \
  "$SHADERC_BUILD/libshaderc/libshaderc.a" \
  "$SHADERC_BUILD/libshaderc_util/libshaderc_util.a" \
  "$SHADERC_BUILD/third_party/glslang/SPIRV/libSPIRV.a" \
  "$SHADERC_BUILD/third_party/glslang/glslang/libglslang.a" \
  "$SHADERC_SYSROOT/lib/"
cp -a -- "$SHADERC_SOURCE/libshaderc/include/shaderc" "$SHADERC_SYSROOT/include/"
[[ $(find "$SHADERC_SYSROOT/lib" -maxdepth 1 -type f -name '*.a' | wc -l) = 4 ]] || {
  printf 'shaderc sysroot must contain exactly four uncombined archives\n' >&2; exit 1;
}
[[ ! -e "$SHADERC_SYSROOT/lib/libshaderc_combined.a" ]] || {
  printf 'shaderc_combined was unexpectedly staged; it is forbidden in this closure\n' >&2; exit 1;
}

PROBE_JS="$ROOT/shaderc-unified/shaderc_to_tint.js"
PROBE_WASM="$ROOT/shaderc-unified/shaderc_to_tint.wasm"
TINT_INCLUDES=(
  -I"$SHADERC_SYSROOT/include" -I"$DAWN" -I"$DAWN/third_party/abseil-cpp"
  -I"$SPVT/include" -I"$SPVT/source" -I"$SPVH/include"
  -I"$SPVH/include/spirv/unified1" -I"$SPIRV_BUILD"
)
mapfile -t SHADERC_ARCHIVES < <(printf '%s\n' \
  "$SHADERC_SYSROOT/lib/libshaderc.a" \
  "$SHADERC_SYSROOT/lib/libshaderc_util.a" \
  "$SHADERC_SYSROOT/lib/libSPIRV.a" \
  "$SHADERC_SYSROOT/lib/libglslang.a")
mapfile -t TINT_ARCHIVES < <(find "$TINT_BUILD/src/tint" -maxdepth 1 -type f -name 'libtint*.a' -print | LC_ALL=C sort)
mapfile -t ABSL_ARCHIVES < <(python3 -c 'import json,sys; pins=json.load(open(sys.argv[1])); root=sys.argv[2]; print("\n".join(root + "/third_party/abseil/absl/" + rel for rel in pins["archives"]["abseil_paths"]))' "$PINS" "$TINT_BUILD")
SPIRV_ARCHIVES=(
  "$SPIRV_BUILD/source/libSPIRV-Tools.a"
  "$SPIRV_BUILD/source/opt/libSPIRV-Tools-opt.a"
)
[[ ${#SHADERC_ARCHIVES[@]} = 4 && ${#TINT_ARCHIVES[@]} = 48 && ${#ABSL_ARCHIVES[@]} = 9 ]] || {
  printf 'unexpected archive counts before semantic probe: shaderc=%s tint=%s abseil=%s\n' \
    "${#SHADERC_ARCHIVES[@]}" "${#TINT_ARCHIVES[@]}" "${#ABSL_ARCHIVES[@]}" >&2; exit 1;
}
em++ "$ROOT/probes/shaderc_to_tint.cc" "${TINT_INCLUDES[@]}" \
  -pthread -msimd128 -fno-exceptions -fno-rtti -std=c++20 \
  -Wl,--start-group "${SHADERC_ARCHIVES[@]}" "${TINT_ARCHIVES[@]}" \
  "${ABSL_ARCHIVES[@]}" "${SPIRV_ARCHIVES[@]}" -Wl,--end-group \
  -sSTACK_SIZE=16777216 -sDEFAULT_PTHREAD_STACK_SIZE=4194304 \
  -sINITIAL_MEMORY=536870912 -sMAXIMUM_MEMORY=4294967296 -sALLOW_MEMORY_GROWTH=1 \
  -sPTHREAD_POOL_SIZE=2 -sEXIT_RUNTIME=1 -o "$PROBE_JS" \
  > "$ROOT/logs/shaderc-to-tint-link.log" 2>&1
[[ -s "$PROBE_JS" && -s "$PROBE_WASM" ]] || { printf 'semantic probe link emitted empty output\n' >&2; exit 1; }
"$NODE" "$PROBE_JS" > "$ROOT/logs/shaderc-to-tint-node.stdout" 2> "$ROOT/logs/shaderc-to-tint-node.stderr"
grep -Fq '@compute @workgroup_size(1u, 1u, 1u)' "$ROOT/logs/shaderc-to-tint-node.stdout" || {
  printf 'semantic probe output lacks expected WGSL compute entry point\n' >&2; exit 1;
}
printf '0\n' > "$ROOT/logs/shaderc-to-tint-node.exit"
python3 "$HERE/write_build_receipts.py" --root "$ROOT" --recipe "$HERE" --jobs "$JOBS"
printf 'GUI_SHADER_DEPENDENCIES_BUILT archives=63 semantic_probe=passed private_em_cache=%s\n' "$EM_CACHE"
