#!/usr/bin/env bash
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
# shellcheck source=web/runtime/path_guard.sh
source "$SCRIPT_DIR/path_guard.sh"
# shellcheck source=web/runtime/activate-emsdk.sh
source "$SCRIPT_DIR/activate-emsdk.sh"

build_dir=""
output_dir=""
emsdk=""
jobs=4
while (($#)); do
  case "$1" in
    --build-dir) build_dir="${2:?}"; shift 2 ;;
    --output-dir) output_dir="${2:?}"; shift 2 ;;
    --emsdk) emsdk="${2:?}"; shift 2 ;;
    --jobs) jobs="${2:?}"; shift 2 ;;
    -h|--help)
      printf '%s\n' 'Usage: build-blender.sh --build-dir DIR --output-dir ABSENT_DIR --emsdk DIR [--jobs 1..4]'
      exit 0
      ;;
    *) printf 'unknown option: %s\n' "$1" >&2; exit 2 ;;
  esac
done
[[ -n "$build_dir" && -n "$output_dir" && -n "$emsdk" ]] || { echo 'build-dir, output-dir, and emsdk are required' >&2; exit 2; }
[[ "$build_dir" = /* && "$emsdk" = /* ]] || { echo 'build-dir and emsdk must be absolute' >&2; exit 2; }
[[ "$output_dir" = /* ]] || { echo 'output-dir must be absolute' >&2; exit 2; }
requested_output_dir="$output_dir"
build_dir="$(realpath -e -- "$build_dir")"
emsdk="$(realpath -e -- "$emsdk")"
build_dir="$(blr_runtime_require_outside_checkout "$build_dir" build-dir "$REPO_ROOT")"
output_dir="$(blr_runtime_require_outside_checkout "$output_dir" output-dir "$REPO_ROOT")"
[[ ! -e "$requested_output_dir" && ! -L "$requested_output_dir" ]] || { echo 'output-dir must not already exist' >&2; exit 2; }
blr_runtime_require_not_within "$output_dir" output-dir "$build_dir" >/dev/null
[[ "$jobs" =~ ^[1-4]$ ]] || { echo 'jobs must be between 1 and 4' >&2; exit 2; }
[[ -f "$build_dir/Makefile" && -f "$build_dir/CMakeCache.txt" ]] || { echo 'build-dir is not a configured CMake tree' >&2; exit 2; }
recorded_recipe="$(sed -n 's/^BLR_RUNTIME_RECIPE_FINGERPRINT_SHA256:INTERNAL=//p' "$build_dir/CMakeCache.txt")"
python3 "$SCRIPT_DIR/recipe_identity.py" verify headless "$recorded_recipe" "$SCRIPT_DIR" || exit 2
node_version="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["emscripten"]["node_version"])' "$SCRIPT_DIR/pins.json")"
node_install_path="$(python3 -c 'import json,sys; version=json.load(open(sys.argv[1]))["emscripten"]["node_version"]; print("node/" + version.removeprefix(chr(118)) + "_64bit")' "$SCRIPT_DIR/pins.json")"
node="$emsdk/$node_install_path/bin/node"
[[ -x "$node" ]] || { echo 'pinned Emscripten Node is missing' >&2; exit 1; }
source_root="$(sed -n 's/^CMAKE_HOME_DIRECTORY:INTERNAL=//p' "$build_dir/CMakeCache.txt")"
sysroot="$(sed -n 's/^CMAKE_FIND_ROOT_PATH:[A-Z_]*=//p' "$build_dir/CMakeCache.txt")"
toolchain="$(sed -n 's/^CMAKE_TOOLCHAIN_FILE:[A-Z_]*=//p' "$build_dir/CMakeCache.txt")"
verification_receipt="$(sed -n 's/^BLR_RUNTIME_VERIFICATION_RECEIPT:FILEPATH=//p' "$build_dir/CMakeCache.txt")"
cache_root="$(sed -n 's/^BLR_RUNTIME_CACHE_ROOT:PATH=//p' "$build_dir/CMakeCache.txt")"
rust_root="$(sed -n 's/^BLR_RUNTIME_RUST_ROOT:PATH=//p' "$build_dir/CMakeCache.txt")"
bridge_receipt="$(sed -n 's/^BLR_RUNTIME_BRIDGE_RECEIPT:FILEPATH=//p' "$build_dir/CMakeCache.txt")"
python_receipt="$(sed -n 's/^BLR_RUNTIME_PYTHON_NATIVE_RECEIPT:FILEPATH=//p' "$build_dir/CMakeCache.txt")"
python_native="$(sed -n 's/^PYTHON_EXECUTABLE:[A-Z_]*=//p' "$build_dir/CMakeCache.txt")"
runtime_assets="$(sed -n 's/^BLR_BROWSER_RUNTIME_ASSETS_DIR:[A-Z_]*=//p' "$build_dir/CMakeCache.txt")"
host_shader_tool="$(sed -n 's/^BLENDER_HOST_SHADER_TOOL:FILEPATH=//p' "$build_dir/CMakeCache.txt")"
rust_staticlib="$(sed -n 's/^BLR_BROWSER_PROBE_ARCHIVE:[A-Z_]*=//p' "$build_dir/CMakeCache.txt")"
em_cache="$(sed -n 's/^BLR_RUNTIME_EM_CACHE:[A-Z_]*=//p' "$build_dir/CMakeCache.txt")"
[[ -n "$source_root" && -n "$sysroot" && -n "$toolchain" && -n "$verification_receipt" && -n "$cache_root" && -n "$rust_root" && -n "$bridge_receipt" && -n "$python_receipt" && -n "$python_native" && -n "$runtime_assets" && -n "$host_shader_tool" && -n "$rust_staticlib" && -n "$em_cache" ]] || {
  echo 'CMake cache lacks source/dependency/receipt roots' >&2
  exit 2
}
source_root="$(realpath -e -- "$source_root")"
sysroot="$(realpath -e -- "$sysroot")"
toolchain="$(realpath -e -- "$toolchain")"
expected_toolchain="$(realpath -e -- "$emsdk/upstream/emscripten/cmake/Modules/Platform/Emscripten.cmake")"
[[ "$toolchain" = "$expected_toolchain" ]] || { echo 'configured CMake toolchain does not match pinned emsdk' >&2; exit 1; }
compiler_cmake="$(find "$build_dir/CMakeFiles" -maxdepth 2 -name CMakeCCompiler.cmake -print -quit)"
compiler_cxx_cmake="$(find "$build_dir/CMakeFiles" -maxdepth 2 -name CMakeCXXCompiler.cmake -print -quit)"
[[ -n "$compiler_cmake" && -n "$compiler_cxx_cmake" ]] || { echo 'CMake compiler identity files are missing' >&2; exit 1; }
configured_cc="$(sed -n 's/^set(CMAKE_C_COMPILER "\(.*\)")$/\1/p' "$compiler_cmake")"
configured_cxx="$(sed -n 's/^set(CMAKE_CXX_COMPILER "\(.*\)")$/\1/p' "$compiler_cxx_cmake")"
[[ "$(realpath -e -- "$configured_cc")" = "$(realpath -e -- "$emsdk/upstream/emscripten/emcc")" ]] || { echo 'configured C compiler does not match pinned emsdk' >&2; exit 1; }
[[ "$(realpath -e -- "$configured_cxx")" = "$(realpath -e -- "$emsdk/upstream/emscripten/em++")" ]] || { echo 'configured C++ compiler does not match pinned emsdk' >&2; exit 1; }
verification_receipt="$(realpath -e -- "$verification_receipt")"
cache_root="$(realpath -e -- "$cache_root")"
rust_root="$(realpath -e -- "$rust_root")"
bridge_receipt="$(realpath -e -- "$bridge_receipt")"
python_receipt="$(realpath -e -- "$python_receipt")"
python_native="$(realpath -e -- "$python_native")"
runtime_assets="$(realpath -e -- "$runtime_assets")"
host_shader_tool="$(realpath -e -- "$host_shader_tool")"
rust_staticlib="$(realpath -e -- "$rust_staticlib")"
em_cache="$(realpath -e -- "$em_cache")"
cache_value() {
  local key="$1"
  sed -n "s/^${key}:[A-Z_]*=//p" "$build_dir/CMakeCache.txt"
}
expect_cache_value() {
  local key="$1" expected="$2" actual
  actual="$(cache_value "$key")"
  [[ "$actual" = "$expected" ]] || { printf 'unexpected CMake cache value for %s: %s\n' "$key" "$actual" >&2; exit 1; }
}
python3 "$SCRIPT_DIR/verify-blender-preset-cache.py" \
  --preset "$SCRIPT_DIR/blender-wasm-headless.cmake" \
  --cache "$build_dir/CMakeCache.txt" --build-dir "$build_dir"
expect_cache_value CMAKE_BUILD_TYPE Release
expect_cache_value CMAKE_C_FLAGS '-pthread -fexceptions -msimd128 -msse4.2'
expect_cache_value CMAKE_CXX_FLAGS '-pthread -fexceptions -msimd128 -msse4.2'
expect_cache_value CMAKE_C_FLAGS_RELEASE '-O2 -DNDEBUG'
expect_cache_value CMAKE_CXX_FLAGS_RELEASE '-O2 -DNDEBUG'
expect_cache_value CMAKE_EXE_LINKER_FLAGS_RELEASE ''
expect_cache_value CMAKE_EXE_LINKER_FLAGS '-pthread -fexceptions -sERROR_ON_UNDEFINED_SYMBOLS=1 -sEXIT_RUNTIME=1 -sINCOMING_MODULE_JS_API=arguments,locateFile,onAbort,onExit,onRuntimeInitialized,preRun,print,printErr,wasmBinary'
expect_cache_value CMAKE_GENERATOR 'Unix Makefiles'
expect_cache_value PYTHON_VERSION 3.13
expect_cache_value BLR_RUNTIME_EM_CACHE "$em_cache"
expect_cache_value CMAKE_CROSSCOMPILING_EMULATOR "$node"
expect_cache_value NODE_JS_EXECUTABLE "$node"
expected_make="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["host_tools"]["make"]["path"])' "$SCRIPT_DIR/pins.json")"
[[ "$(realpath -e -- "$(cache_value CMAKE_MAKE_PROGRAM)")" = "$(realpath -e -- "$expected_make")" ]] || { echo 'configured make program does not match pinned host make' >&2; exit 1; }
[[ "$(realpath -e -- "$(cache_value CMAKE_PREFIX_PATH)")" = "$sysroot" ]] || { echo 'CMake prefix path does not match verified sysroot' >&2; exit 1; }
[[ "$(realpath -e -- "$(cache_value PYTHON_EXECUTABLE)")" = "$python_native" ]] || { echo 'CMake native Python path mismatch' >&2; exit 1; }
[[ "$(realpath -e -- "$(cache_value PYTHON_INCLUDE_DIR)")" = "$(realpath -e -- "$sysroot/include/python3.13")" ]] || { echo 'CMake Python include path mismatch' >&2; exit 1; }
[[ "$(realpath -e -- "$(cache_value PYTHON_INCLUDE_CONFIG_DIR)")" = "$(realpath -e -- "$sysroot/include/python3.13")" ]] || { echo 'CMake Python config include path mismatch' >&2; exit 1; }
[[ "$(realpath -e -- "$(cache_value PYTHON_LIBRARY)")" = "$(realpath -e -- "$sysroot/lib/libpython3.13.a")" ]] || { echo 'CMake Python library path mismatch' >&2; exit 1; }
[[ "$(realpath -e -- "$(cache_value PYTHON_LIBPATH)")" = "$(realpath -e -- "$sysroot/lib")" ]] || { echo 'CMake Python library directory mismatch' >&2; exit 1; }
[[ "$(realpath -e -- "$(cache_value PYTHON_SITE_PACKAGES)")" = "$(realpath -e -- "$sysroot/lib/python3.13/site-packages")" ]] || { echo 'CMake Python site-packages path mismatch' >&2; exit 1; }
for input in "$build_dir" "$source_root" "$sysroot" "$toolchain" "$cache_root" "$rust_root" "$bridge_receipt" "$python_receipt" "$python_native" "$runtime_assets" "$host_shader_tool" "$rust_staticlib"; do
  blr_runtime_require_disjoint "$em_cache" em-cache "$input" build-input
done
for input in "$source_root" "$sysroot" "$toolchain" "$emsdk" "$cache_root" "$rust_root" "$bridge_receipt" "$python_receipt" "$python_native" "$runtime_assets" "$host_shader_tool" "$rust_staticlib" "$em_cache"; do
  blr_runtime_require_disjoint "$output_dir" output-dir "$input" input-root
done
expected_node_sha="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["emscripten"]["tool_sha256"]["node"])' "$SCRIPT_DIR/pins.json")"
printf '%s  %s\n' "$expected_node_sha" "$node" | sha256sum -c -
[[ "$("$node" --version)" = "$node_version" ]] || { printf 'expected pinned Node %s\n' "$node_version" >&2; exit 1; }
[[ -f "$cache_root/.blr-runtime-cache-v1" ]] || { echo 'cache root lacks its private ownership marker' >&2; exit 2; }
blr_activate_emsdk "$emsdk" "$em_cache"
[[ "$BLR_EFFECTIVE_EM_CACHE" = "$em_cache" ]] || { echo 'effective Emscripten cache differs from configured CMake cache' >&2; exit 1; }
output_id="$(basename -- "$output_dir")"
[[ "$output_id" =~ ^[a-zA-Z0-9][a-zA-Z0-9._-]*$ ]] || { echo 'output-dir basename must be a simple identifier' >&2; exit 2; }
prebuild_receipt="$cache_root/runtime-dependency-verification-prebuild-$output_id.json"
[[ ! -e "$prebuild_receipt" && ! -L "$prebuild_receipt" ]] || { echo "pre-build verification receipt already exists: $prebuild_receipt" >&2; exit 2; }
"$SCRIPT_DIR/verify-dependencies.sh" \
  --cache-root "$cache_root" --emsdk "$emsdk" --rust-root "$rust_root" \
  --sysroot "$sysroot" --python-native "$python_native" \
  --python-native-receipt "$python_receipt" --runtime-assets "$runtime_assets" \
  --blender-source "$source_root" --rust-staticlib "$rust_staticlib" \
  --bridge-receipt "$bridge_receipt" --host-shader-tool "$host_shader_tool" \
  --host-shader-receipt "$host_shader_tool.receipt.json" --receipt "$prebuild_receipt"
postbuild_receipt="$cache_root/runtime-dependency-verification-postbuild-$output_id.json"
[[ ! -e "$postbuild_receipt" && ! -L "$postbuild_receipt" ]] || { echo "post-build verification receipt already exists: $postbuild_receipt" >&2; exit 2; }
log="$cache_root/blender-build-$output_id.log"
[[ ! -e "$log" && ! -L "$log" ]] || { echo "build log already exists: $log" >&2; exit 2; }
set -o noclobber
exec {log_fd}> "$log"
set +o noclobber
if PATH="$(dirname -- "$node"):$PATH" cmake --build "$build_dir" --target blender --parallel "$jobs" >&"$log_fd" 2>&1; then
  :
else
  rc=$?
  tail -n 100 "$log" >&2
  exit "$rc"
fi
"$SCRIPT_DIR/verify-dependencies.sh" \
  --cache-root "$cache_root" --emsdk "$emsdk" --rust-root "$rust_root" \
  --sysroot "$sysroot" --python-native "$python_native" \
  --python-native-receipt "$python_receipt" --runtime-assets "$runtime_assets" \
  --blender-source "$source_root" --rust-staticlib "$rust_staticlib" \
  --bridge-receipt "$bridge_receipt" --host-shader-tool "$host_shader_tool" \
  --host-shader-receipt "$host_shader_tool.receipt.json" --receipt "$postbuild_receipt"
cmp -s "$prebuild_receipt" "$postbuild_receipt" || {
  echo 'runtime dependency receipt changed during Blender build' >&2
  exit 1
}
[[ -s "$build_dir/bin/blender.js" && -s "$build_dir/bin/blender.wasm" ]] || {
  echo 'Blender build returned without both expected artifacts' >&2
  exit 1
}
mkdir -p -- "$(dirname "$output_dir")"
mkdir "$output_dir"
cp -- "$build_dir/bin/blender.js" "$output_dir/blender.js"
cp -- "$build_dir/bin/blender.wasm" "$output_dir/blender.wasm"
compression_json="$("$node" - "$output_dir/blender.wasm" "$output_dir/blender.wasm.gz" <<'NODE'
const fs = require('fs');
const crypto = require('crypto');
const zlib = require('zlib');
const raw = fs.readFileSync(process.argv[2]);
const options = { level: 9, mtime: 0 };
const first = zlib.gzipSync(raw, options);
const second = zlib.gzipSync(raw, options);
if (!first.equals(second)) throw new Error('pinned Node gzip output is not byte-deterministic');
fs.writeFileSync(process.argv[3], first);
const digest = (bytes) => crypto.createHash('sha256').update(bytes).digest('hex');
process.stdout.write(JSON.stringify({
  tool: 'node', node_version: process.version, zlib_version: process.versions.zlib,
  level: 9, mtime: 0, command: 'node zlib.gzipSync(level=9,mtime=0)',
  raw_sha256: digest(raw), gzip_sha256: digest(first),
}) + '\n');
NODE
)"
python3 - "$output_dir" "$compression_json" "$node_version" <<'PY'
import hashlib
import json
import pathlib
import sys

root = pathlib.Path(sys.argv[1])
compression = json.loads(sys.argv[2])
expected_node = sys.argv[3]
files = {}
for name in ("blender.js", "blender.wasm", "blender.wasm.gz"):
    data = (root / name).read_bytes()
    if not data:
        raise SystemExit(f"empty runtime output: {name}")
    files[name] = {"size": len(data), "sha256": hashlib.sha256(data).hexdigest()}
if compression["raw_sha256"] != files["blender.wasm"]["sha256"]:
    raise SystemExit("gzip attestation raw Wasm hash mismatch")
if compression["gzip_sha256"] != files["blender.wasm.gz"]["sha256"]:
    raise SystemExit("gzip attestation compressed Wasm hash mismatch")
if compression["node_version"] != expected_node:
    raise SystemExit(f"unexpected gzip Node version: {compression['node_version']}")
payload = {"schema": "blr-runtime-input-v1", "files": files, "compression": compression}
with (root / "runtime-input.json").open("x", encoding="utf-8") as stream:
    json.dump(payload, stream, indent=2)
    stream.write("\n")
print(json.dumps(payload, sort_keys=True))
PY
python3 - "$build_dir" "$output_dir" "$prebuild_receipt" "$SCRIPT_DIR/build-blender.sh" <<'PY'
import hashlib
import json
import pathlib
import subprocess
import sys

build, output, verification, script = map(pathlib.Path, sys.argv[1:])
cache = (build / "CMakeCache.txt").read_text()
def cache_value(key):
    prefix = f"{key}:"
    for line in cache.splitlines():
        if line.startswith(prefix):
            return line.split("=", 1)[1]
    raise SystemExit(f"CMake cache lacks {key}")
source = pathlib.Path(cache_value("CMAKE_HOME_DIRECTORY"))
archive = pathlib.Path(cache_value("BLR_BROWSER_PROBE_ARCHIVE"))
def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()
tracked_diff = subprocess.check_output(["git", "-C", str(source), "diff", "--binary", "--full-index", "HEAD"])
outputs = {}
for name in ("blender.js", "blender.wasm", "blender.wasm.gz"):
    path = output / name
    outputs[name] = {"size": path.stat().st_size, "sha256": sha(path)}
payload = {
    "schema": "blr-runtime-build-v1",
    "blender_revision": subprocess.check_output(["git", "-C", str(source), "rev-parse", "HEAD"], text=True).strip(),
    "blender_tracked_diff_sha256": hashlib.sha256(tracked_diff).hexdigest(),
    "build_script_sha256": sha(script),
    "recipe_fingerprint_sha256": cache_value("BLR_RUNTIME_RECIPE_FINGERPRINT_SHA256"),
    "bridge_archive": {"name": archive.name, "size": archive.stat().st_size, "sha256": sha(archive)},
    "emscripten_cache_path": cache_value("BLR_RUNTIME_EM_CACHE"),
    "verification_receipt_sha256": sha(verification),
    "outputs": outputs,
}
receipt = pathlib.Path(str(output) + ".build-receipt.json")
with receipt.open("x", encoding="utf-8") as stream:
    json.dump(payload, stream, indent=2, sort_keys=True)
    stream.write("\n")
print(json.dumps(payload, sort_keys=True))
PY
