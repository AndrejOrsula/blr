#!/usr/bin/env bash
set -euo pipefail
umask 077

TOOLS_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$TOOLS_DIR/../../.." && pwd)"
# shellcheck source=web/runtime/path_guard.sh
source "$TOOLS_DIR/../path_guard.sh"
source_dir="" build_dir="" emsdk="" em_cache="" sysroot="" dependencies_root="" rust_root="" reuse_build_dir=0 source_draft_receipt="" source_freeze_receipt="" source_acquisition_receipt="" python_native_receipt=""
python_native="" rust_staticlib="" bridge_receipt="" runtime_assets="" host_shader_tool=""
shaderc_receipt="" tint_receipt=""
bridge_attestation=""
hydration_receipt=""
shaderc_include="" shaderc_libraries="" tint_include="" tint_libraries=""
dawn_include="" spirv_include="" spirv_libraries="" abseil_include="" abseil_libraries=""

usage() {
  cat <<'EOF'
Usage: configure-gui.sh --source-dir DIR --build-dir DIR --emsdk DIR --em-cache DIR
  --sysroot DIR --dependencies-root DIR --rust-root DIR --python-native FILE --rust-staticlib FILE --bridge-receipt FILE
  --source-draft-receipt FILE
  --source-freeze-receipt FILE
  --source-acquisition-receipt FILE
  --python-native-receipt FILE
  --shaderc-receipt FILE --tint-receipt FILE
  --bridge-attestation FILE
  --hydration-receipt FILE
  --runtime-assets DIR --host-shader-tool FILE --shaderc-include DIR --shaderc-libraries FILES
  --tint-include DIR --tint-libraries FILES --dawn-include DIR
  --spirv-include DIR --spirv-libraries FILES --abseil-include DIR --abseil-libraries FILES

FILES is a semicolon-separated, explicitly ordered archive list. Pass --jobs only to build-gui.sh.
For an existing configured build, pass --reuse-build-dir to reconfigure it in place.
EOF
}
while (($#)); do
  case "$1" in
    --source-dir) source_dir="${2:?}"; shift 2 ;;
    --build-dir) build_dir="${2:?}"; shift 2 ;;
    --reuse-build-dir) reuse_build_dir=1; shift ;;
    --source-draft-receipt) source_draft_receipt="${2:?}"; shift 2 ;;
    --source-freeze-receipt) source_freeze_receipt="${2:?}"; shift 2 ;;
    --source-acquisition-receipt) source_acquisition_receipt="${2:?}"; shift 2 ;;
    --python-native-receipt) python_native_receipt="${2:?}"; shift 2 ;;
    --emsdk) emsdk="${2:?}"; shift 2 ;;
    --em-cache) em_cache="${2:?}"; shift 2 ;;
    --sysroot) sysroot="${2:?}"; shift 2 ;;
    --dependencies-root) dependencies_root="${2:?}"; shift 2 ;;
    --rust-root) rust_root="${2:?}"; shift 2 ;;
    --python-native) python_native="${2:?}"; shift 2 ;;
    --rust-staticlib) rust_staticlib="${2:?}"; shift 2 ;;
    --bridge-receipt) bridge_receipt="${2:?}"; shift 2 ;;
    --bridge-attestation) bridge_attestation="${2:?}"; shift 2 ;;
    --hydration-receipt) hydration_receipt="${2:?}"; shift 2 ;;
    --shaderc-receipt) shaderc_receipt="${2:?}"; shift 2 ;;
    --tint-receipt) tint_receipt="${2:?}"; shift 2 ;;
    --runtime-assets) runtime_assets="${2:?}"; shift 2 ;;
    --host-shader-tool) host_shader_tool="${2:?}"; shift 2 ;;
    --shaderc-include) shaderc_include="${2:?}"; shift 2 ;;
    --shaderc-libraries) shaderc_libraries="${2:?}"; shift 2 ;;
    --tint-include) tint_include="${2:?}"; shift 2 ;;
    --tint-libraries) tint_libraries="${2:?}"; shift 2 ;;
    --dawn-include) dawn_include="${2:?}"; shift 2 ;;
    --spirv-include) spirv_include="${2:?}"; shift 2 ;;
    --spirv-libraries) spirv_libraries="${2:?}"; shift 2 ;;
    --abseil-include) abseil_include="${2:?}"; shift 2 ;;
    --abseil-libraries) abseil_libraries="${2:?}"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done

for name in source_dir build_dir emsdk em_cache sysroot dependencies_root rust_root python_native python_native_receipt rust_staticlib bridge_receipt bridge_attestation source_draft_receipt source_freeze_receipt source_acquisition_receipt shaderc_receipt tint_receipt hydration_receipt runtime_assets host_shader_tool shaderc_include shaderc_libraries tint_include tint_libraries dawn_include spirv_include spirv_libraries abseil_include abseil_libraries; do
  [[ -n "${!name}" ]] || { printf 'missing required input: %s\n' "$name" >&2; usage >&2; exit 2; }
done
[[ "$build_dir" = /* ]] || { echo 'build-dir must be an absolute path' >&2; exit 2; }
for name in source_dir emsdk em_cache sysroot dependencies_root rust_root python_native python_native_receipt rust_staticlib bridge_receipt bridge_attestation source_draft_receipt source_freeze_receipt source_acquisition_receipt shaderc_receipt tint_receipt hydration_receipt runtime_assets host_shader_tool shaderc_include tint_include dawn_include spirv_include abseil_include; do
  [[ "${!name}" = /* && -e "${!name}" ]] || { printf 'input does not exist or is not absolute: %s=%s\n' "$name" "${!name}" >&2; exit 2; }
done
source_dir="$(realpath -e -- "$source_dir")"
emsdk="$(realpath -e -- "$emsdk")"
em_cache="$(realpath -e -- "$em_cache")"
sysroot="$(realpath -e -- "$sysroot")"
dependencies_root="$(realpath -e -- "$dependencies_root")"
rust_root="$(realpath -e -- "$rust_root")"
if ((reuse_build_dir)); then
  build_dir="$(realpath -e -- "$build_dir")"
  [[ -f "$build_dir/CMakeCache.txt" && -f "$build_dir/Makefile" ]] || { echo 'reuse build-dir must be an existing configured CMake tree' >&2; exit 2; }
else
  build_dir="$(realpath -m -- "$build_dir")"
  [[ ! -e "$build_dir" ]] || { echo 'build-dir must be absent unless --reuse-build-dir is set' >&2; exit 2; }
fi
for path in "$source_dir" "$build_dir" "$emsdk" "$em_cache" "$sysroot" "$dependencies_root" "$rust_root" "$python_native" "$python_native_receipt" "$rust_staticlib" "$bridge_receipt" "$bridge_attestation" "$source_draft_receipt" "$source_freeze_receipt" "$source_acquisition_receipt" "$shaderc_receipt" "$tint_receipt" "$hydration_receipt" "$runtime_assets" "$host_shader_tool" "$shaderc_include" "$tint_include" "$dawn_include" "$spirv_include" "$abseil_include"; do
  canonical="$(realpath -m -- "$path")"
  case "$canonical/" in "$REPO_ROOT/"*) printf 'GUI build input/output must stay outside the checkout: %s\n' "$canonical" >&2; exit 2 ;; esac
done
for path in "$source_dir" "$emsdk" "$em_cache" "$sysroot" "$dependencies_root" "$rust_root" "$python_native" "$python_native_receipt" "$rust_staticlib" "$bridge_receipt" "$bridge_attestation" "$source_draft_receipt" "$source_freeze_receipt" "$source_acquisition_receipt" "$shaderc_receipt" "$tint_receipt" "$hydration_receipt" "$runtime_assets" "$host_shader_tool" "$shaderc_include" "$tint_include" "$dawn_include" "$spirv_include" "$abseil_include"; do
  blr_runtime_require_disjoint "$build_dir" build-dir "$path" build-input >/dev/null
done
if ((reuse_build_dir)); then
  [[ "$(sed -n 's/^CMAKE_HOME_DIRECTORY:INTERNAL=//p' "$build_dir/CMakeCache.txt")" = "$source_dir" ]] || { echo 'existing build-dir belongs to a different source tree' >&2; exit 2; }
  prior_receipt="${build_dir}.configure-receipt-before-reconfigure.json"
  [[ -f "${build_dir}.configure-receipt.json" ]] || { echo 'reconfigure requires an existing GUI recipe receipt; refusing an unowned build directory' >&2; exit 2; }
  python3 - "${build_dir}.configure-receipt.json" "$source_dir" "$build_dir" <<'PY'
import json
from pathlib import Path
import sys
receipt, source, build = Path(sys.argv[1]), str(Path(sys.argv[2]).resolve()), str(Path(sys.argv[3]).resolve())
data = json.loads(receipt.read_text(encoding="utf-8"))
if data.get("schema") != "blr-blender-gui-configure-v1" or data.get("source_path") != source or data.get("build_path") != build:
    raise SystemExit("existing configure receipt does not prove this recipe owns the selected build directory")
PY
  if [[ -f "${build_dir}.configure-receipt.json" && ! -e "$prior_receipt" ]]; then
    cp -- "${build_dir}.configure-receipt.json" "$prior_receipt"
  fi
fi
[[ -d "$em_cache" && -w "$em_cache" ]] || { echo 'em-cache must be an existing writable isolated directory' >&2; exit 2; }
for path in "$source_dir" "$build_dir" "$emsdk" "$sysroot" "$dependencies_root" "$rust_root" "$python_native" "$python_native_receipt" "$rust_staticlib" "$bridge_receipt" "$bridge_attestation" "$source_draft_receipt" "$source_freeze_receipt" "$source_acquisition_receipt" "$shaderc_receipt" "$tint_receipt" "$hydration_receipt" "$runtime_assets" "$host_shader_tool" "$shaderc_include" "$tint_include" "$dawn_include" "$spirv_include" "$abseil_include"; do
  blr_runtime_require_disjoint "$em_cache" em-cache "$path" build-input >/dev/null
done
blr_runtime_require_disjoint "$source_dir" source-dir "$runtime_assets" runtime-assets >/dev/null
sdk_cache="$(realpath -e -- "$emsdk/upstream/emscripten/cache")"
case "$em_cache/" in "$sdk_cache/"*) echo 'em-cache must not be the SDK cache or its child' >&2; exit 2 ;; esac
case "$sdk_cache/" in "$em_cache/"*) echo 'em-cache must not contain the SDK cache' >&2; exit 2 ;; esac
[[ -f "$source_dir/CMakeLists.txt" && -f "$source_dir/.git/HEAD" ]] || { echo 'source-dir must be a Git checkout' >&2; exit 2; }
base_revision="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["blender"]["revision"])' "$TOOLS_DIR/../pins.json")"
[[ "$(git -C "$source_dir" rev-parse HEAD)" = "$base_revision" ]] || { echo 'source base revision is not the pinned Blender revision' >&2; exit 1; }
[[ -f "$emsdk/emsdk_env.sh" && -f "$emsdk/upstream/emscripten/tools/ports/emdawnwebgpu.py" ]] || { echo 'pinned Emscripten SDK or WebGPU port is missing' >&2; exit 2; }
[[ -f "$sysroot/lib/libpython3.13.a" && -f "$sysroot/lib/libexpat.a" ]] || { echo 'verified wasm sysroot is missing CPython or Expat' >&2; exit 2; }
[[ -x "$python_native" && -f "$rust_staticlib" && -f "$bridge_receipt" && -x "$host_shader_tool" ]] || { echo 'Python, Rust archive/receipt, or host shader tool is invalid' >&2; exit 2; }
python3 "$TOOLS_DIR/verify-source-freeze.py" --draft-receipt "$source_draft_receipt" --freeze-receipt "$source_freeze_receipt" \
  --patch "$(dirname "$source_freeze_receipt")/blender-gui-draft.patch" --runtime-manifest "$runtime_assets/MANIFEST.gui.json"
python3 - "$source_freeze_receipt" "$source_acquisition_receipt" <<'PY'
import hashlib
import json
from pathlib import Path
import sys
freeze_path, acquisition_path = map(Path, sys.argv[1:])
acquisition = json.loads(acquisition_path.read_text(encoding="utf-8"))
if acquisition.get("schema") != "blr-blender-gui-source-acquisition-v1" or acquisition.get("source_freeze_receipt_sha256") != hashlib.sha256(freeze_path.read_bytes()).hexdigest() or acquisition.get("source_freeze_receipt_path") != str(freeze_path):
    raise SystemExit("GUI source acquisition receipt does not bind the selected freeze")
PY
python3 "$TOOLS_DIR/verify-toolchain.py" --emsdk "$emsdk" --rust-root "$rust_root" --em-cache "$em_cache" --sysroot "$sysroot" --python-native "$python_native" --python-native-receipt "$python_native_receipt" \
  --bridge-archive "$rust_staticlib" --bridge-receipt "$bridge_receipt" --bridge-attestation "$bridge_attestation"
[[ -d "$runtime_assets/root" && -f "$runtime_assets/MANIFEST.gui.json" ]] || { echo 'GUI runtime asset tree lacks its staged manifest or root' >&2; exit 2; }
python3 "$TOOLS_DIR/verify-gui-assets.py" --runtime-assets "$runtime_assets"

check_files() {
  local spec="$1" label="$2" entry
  [[ "$spec" != *';;'* && "$spec" != ';'* && "$spec" != *';' ]] || { printf 'empty list element for %s\n' "$label" >&2; exit 2; }
  IFS=';' read -r -a entries <<< "$spec"
  ((${#entries[@]} > 0)) || { printf 'empty input list for %s\n' "$label" >&2; exit 2; }
  for entry in "${entries[@]}"; do
    [[ "$entry" = /* && -f "$entry" ]] || { printf '%s archive is absent or not absolute: %s\n' "$label" "$entry" >&2; exit 2; }
  done
}
check_files "$shaderc_libraries" shaderc
check_files "$tint_libraries" tint
check_files "$spirv_libraries" SPIRV
check_files "$abseil_libraries" Abseil
[[ "$(tr ';' '\n' <<<"$shaderc_libraries" | wc -l)" = 4 ]] || { echo 'shaderc closure must contain exactly four uncombined archives' >&2; exit 1; }
[[ "$(tr ';' '\n' <<<"$tint_libraries" | wc -l)" = 48 && "$(tr ';' '\n' <<<"$spirv_libraries" | wc -l)" = 2 && "$(tr ';' '\n' <<<"$abseil_libraries" | wc -l)" = 9 ]] || { echo 'Tint, SPIRV-Tools, and Abseil closure counts do not match the reviewed 59-archive set' >&2; exit 1; }
all_archive_paths="$(printf '%s\n' "$shaderc_libraries" "$tint_libraries" "$abseil_libraries" "$spirv_libraries" | tr ';' '\n')"
[[ "$(sort -u <<<"$all_archive_paths" | wc -l)" = 63 ]] || { echo 'WebGPU archives are duplicated or the 63-archive closure is incomplete' >&2; exit 1; }
! grep -q 'shaderc_combined' <<<"$all_archive_paths" || { echo 'combined shaderc archive is prohibited' >&2; exit 1; }
while IFS= read -r path; do
  canonical="$(realpath -e -- "$path")"
  case "$canonical/" in "$REPO_ROOT/"*) printf 'WebGPU archives must stay outside the repository: %s\n' "$canonical" >&2; exit 2 ;; esac
  blr_runtime_require_disjoint "$build_dir" build-dir "$canonical" webgpu-archive >/dev/null
done <<<"$all_archive_paths"
python3 "$TOOLS_DIR/verify-archive-inputs.py" --shaderc-receipt "$shaderc_receipt" --tint-receipt "$tint_receipt" --dependencies-root "$dependencies_root" \
  --shaderc-libraries "$shaderc_libraries" --tint-libraries "$tint_libraries" \
  --abseil-libraries "$abseil_libraries" --spirv-libraries "$spirv_libraries"
if ((reuse_build_dir)); then
  python3 "$TOOLS_DIR/../reconfigure-sysroot-cache.py" \
    --cache "$build_dir/CMakeCache.txt" --sysroot "$sysroot"
fi

configure_kind=configure
if ((reuse_build_dir)); then configure_kind=reconfigure; fi
log="$(dirname "$build_dir")/$(basename "$build_dir").${configure_kind}.log"
[[ ! -e "$log" ]] || { echo "configure log already exists: $log" >&2; exit 2; }
source_inventory="$build_dir.${configure_kind}.source-content-inventory.json"
preconfigure_inventory="$source_inventory.preconfigure"
[[ ! -e "$source_inventory" && ! -e "$preconfigure_inventory" ]] || { echo 'configure source inventory output already exists; preserving prior evidence' >&2; exit 2; }
python3 "$TOOLS_DIR/source-content-inventory.py" --source-dir "$source_dir" --assets-manifest "$runtime_assets/MANIFEST.gui.json" --output "$preconfigure_inventory"
python3 - "$preconfigure_inventory" "$source_draft_receipt" "$source_freeze_receipt" <<'PY'
import json
from pathlib import Path
import sys
inventory_path, draft_path, freeze_path = map(Path, sys.argv[1:])
inventory = json.loads(inventory_path.read_text(encoding="utf-8"))
draft = json.loads(draft_path.read_text(encoding="utf-8"))
freeze = json.loads(freeze_path.read_text(encoding="utf-8"))
if inventory.get("inventory_sha256") != draft.get("inventory_sha256") or inventory.get("inventory_sha256") != freeze.get("inventory_sha256"):
    raise SystemExit("acquired Blender source differs from frozen source inventory")
PY
# shellcheck source=/dev/null
source "$emsdk/emsdk_env.sh" >/dev/null
export EM_CONFIG="$emsdk/.emscripten"
export EM_CACHE="$em_cache"
[[ "$(realpath -e -- "$(em-config CACHE)")" = "$em_cache" ]] || { echo 'effective Emscripten cache is not the isolated GUI cache' >&2; exit 1; }
expected_emcc="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["emscripten"]["emcc_version"])' "$TOOLS_DIR/../pins.json")"
[[ "$(emcc --version | head -n 1)" = "emcc (Emscripten gcc/clang-like replacement + linker emulating GNU ld) $expected_emcc" ]] || { echo "expected pinned Emscripten $expected_emcc" >&2; exit 1; }
node_install_path="$(python3 -c 'import json,sys; version=json.load(open(sys.argv[1]))["emscripten"]["node_version"]; print("node/" + version.removeprefix(chr(118)) + "_64bit")' "$TOOLS_DIR/../pins.json")"
node="$emsdk/$node_install_path/bin/node"
[[ -x "$node" ]] || { echo 'pinned Emscripten Node is missing' >&2; exit 1; }
port_version="$(python3 -c 'import runpy,sys; print(runpy.run_path(sys.argv[1])["_VERSION"])' "$emsdk/upstream/emscripten/tools/ports/emdawnwebgpu.py")"
[[ "$port_version" = v20260423.175430 ]] || { echo "unexpected emdawnwebgpu port pin: $port_version" >&2; exit 1; }
port_package_sha512="$(python3 -c 'import runpy,sys; print(runpy.run_path(sys.argv[1])["SHA512"])' "$emsdk/upstream/emscripten/tools/ports/emdawnwebgpu.py")"
[[ "$port_package_sha512" = 42784f70b67197c614322f9fabb0f1dc64228a0de10e88f99941fa9d29bee9ad6683f4651d4eefd5a7a9fbd1f976eb522b190b683219ed1793e9b531c602ffa6 ]] || { echo 'emdawnwebgpu package hash does not match its recorded pin' >&2; exit 1; }
port_script_sha512="$(python3 -c 'import hashlib,sys; print(hashlib.sha512(open(sys.argv[1],"rb").read()).hexdigest())' "$emsdk/upstream/emscripten/tools/ports/emdawnwebgpu.py")"
[[ "$port_script_sha512" = de8f5702b7c270bbcc7fbc8a3bc194071fd39ebcbe1bc1221107c70eb193de7b2756f3505e5039bc3addc145afa0c96df6359c7cd6efe916809e3ffcebbe8356 ]] || { echo 'emdawnwebgpu port script differs from the recorded SDK bytes' >&2; exit 1; }

shader_path_remap_flag() {
  local escaped_root="${dependencies_root//\\/\\\\}"
  escaped_root="${escaped_root//\"/\\\"}"
  printf -- '-ffile-prefix-map="%s"=/blr-shader-dependencies' "$escaped_root"
}
SHADER_PATH_REMAP_FLAG="$(shader_path_remap_flag)"
c_flags="-pthread -fexceptions -msimd128 -msse4.2 --use-port=emdawnwebgpu $SHADER_PATH_REMAP_FLAG"
link_flags='-pthread -fexceptions -msimd128 -msse4.2 --use-port=emdawnwebgpu -sERROR_ON_UNDEFINED_SYMBOLS=1 -sEXIT_RUNTIME=0 -sDEFAULT_TO_CXX -sINCOMING_MODULE_JS_API=arguments,canvas,locateFile,onAbort,onExit,onRuntimeInitialized,preRun,printErr,wasmBinary'
if PATH="$(dirname -- "$node"):$PATH" cmake \
  -S "$source_dir" -B "$build_dir" -G 'Unix Makefiles' \
  -C "$TOOLS_DIR/blender-wasm-gui.cmake" \
  -DCMAKE_TOOLCHAIN_FILE="$emsdk/upstream/emscripten/cmake/Modules/Platform/Emscripten.cmake" \
  -DCMAKE_CROSSCOMPILING_EMULATOR:FILEPATH="$node" \
  -DNODE_JS_EXECUTABLE:FILEPATH="$node" \
  -DCMAKE_BUILD_TYPE=Release -DCMAKE_PREFIX_PATH="$sysroot" -DCMAKE_FIND_ROOT_PATH="$sysroot" \
  -DCMAKE_FIND_ROOT_PATH_MODE_LIBRARY=ONLY -DCMAKE_FIND_ROOT_PATH_MODE_INCLUDE=ONLY -DCMAKE_FIND_ROOT_PATH_MODE_PACKAGE=ONLY \
  -DCMAKE_C_FLAGS="$c_flags" -DCMAKE_CXX_FLAGS="$c_flags" -DCMAKE_EXE_LINKER_FLAGS="$link_flags" \
  -DBLR_SHADER_PATH_REMAP_FLAG:STRING="$SHADER_PATH_REMAP_FLAG" \
  -DPYTHON_EXECUTABLE="$python_native" \
  -DPYTHON_INCLUDE_DIR="$sysroot/include/python3.13" -DPYTHON_INCLUDE_CONFIG_DIR:PATH="$sysroot/include/python3.13" \
  -DPYTHON_LIBRARY="$sysroot/lib/libpython3.13.a" -DPYTHON_LIBPATH="$sysroot/lib" \
  -DPYTHON_VERSION=3.13 -DPYTHON_SITE_PACKAGES="$sysroot/lib/python3.13/site-packages" \
  -DBLENDER_HOST_SHADER_TOOL:FILEPATH="$host_shader_tool" \
  -DBLR_BROWSER_PROBE_ARCHIVE="$rust_staticlib" -DBLR_BROWSER_RUNTIME_ASSETS_DIR="$runtime_assets" \
  -DBLR_WEBGPU_SHADERC_INCLUDE_DIR:PATH="$shaderc_include" -DBLR_WEBGPU_SHADERC_LIBRARIES:STRING="$shaderc_libraries" \
  -DBLR_WEBGPU_TINT_INCLUDE_DIR:PATH="$tint_include" -DBLR_WEBGPU_TINT_LIBRARIES:STRING="$tint_libraries" \
  -DBLR_WEBGPU_DAWN_INCLUDE_DIR:PATH="$dawn_include" \
  -DBLR_WEBGPU_SPIRV_INCLUDE_DIR:PATH="$spirv_include" -DBLR_WEBGPU_SPIRV_LIBRARIES:STRING="$spirv_libraries" \
  -DBLR_WEBGPU_ABSEIL_INCLUDE_DIR:PATH="$abseil_include" -DBLR_WEBGPU_ABSEIL_LIBRARIES:STRING="$abseil_libraries" \
  -DCMAKE_INSTALL_PREFIX="$build_dir/install" > "$log" 2>&1; then
  printf 'BLENDER_GUI_CONFIGURE_OK source=%s build=%s emdawnwebgpu=%s\n' "$(git -C "$source_dir" rev-parse HEAD)" "$build_dir" "$port_version"
else
  rc=$?
  tail -n 100 "$log" >&2
  exit "$rc"
fi
python3 - "$build_dir" "$dependencies_root" <<'PY'
from pathlib import Path
import shlex
import sys

build, dependencies = Path(sys.argv[1]), Path(sys.argv[2]).resolve(strict=True)
mapping = f"-ffile-prefix-map={dependencies}=/blr-shader-dependencies"
escaped_dependencies = str(dependencies).replace("\\", "\\\\").replace('"', '\\"')
selected_flag = f'-ffile-prefix-map="{escaped_dependencies}"=/blr-shader-dependencies'
cache = {}
for line in (build / "CMakeCache.txt").read_text(encoding="utf-8").splitlines():
    key, separator, value = line.partition("=")
    if separator:
        cache[key.split(":", 1)[0]] = value
for key in ("CMAKE_C_FLAGS", "CMAKE_CXX_FLAGS"):
    cache[key] = shlex.split(cache.get(key, ""))
for key in ("CMAKE_C_FLAGS", "CMAKE_CXX_FLAGS"):
    if mapping not in cache.get(key, []):
        raise SystemExit(f"configured GUI {key} lost shader SDK path remap")
if cache.get("BLR_SHADER_PATH_REMAP_FLAG") != selected_flag:
    raise SystemExit("configured GUI shader build-info map differs from the exact selected remap")
header = build / "source/creator/buildinfo_static.h"
if not header.is_file():
    raise SystemExit(f"generated GUI build-info header is missing: {header}")
header_text = header.read_text(encoding="utf-8")
if str(dependencies) in header_text or "/blr-shader-dependencies" in header_text:
    raise SystemExit("generated GUI build-info header retains the shader dependency remap")
for macro in ("BUILD_CFLAGS", "BUILD_CXXFLAGS"):
    line = next(
        (line for line in header_text.splitlines() if line.startswith(f"#define {macro} ")),
        None,
    )
    if line is None or "-pthread" not in line or "--use-port=emdawnwebgpu" not in line:
        raise SystemExit(f"generated GUI {macro} lost effective compiler flags")
gpu_flags = build / "source/blender/gpu/CMakeFiles/bf_gpu.dir/flags.make"
make_flags = {}
if not gpu_flags.is_file():
    raise SystemExit(f"generated bf_gpu compile flags are missing: {gpu_flags}")
for line in gpu_flags.read_text(encoding="utf-8").splitlines():
    key, separator, value = line.partition("=")
    if separator and key.strip() in ("C_FLAGS", "CXX_FLAGS"):
        make_flags[key.strip()] = shlex.split(value)
if not make_flags.get("CXX_FLAGS") or mapping not in make_flags["CXX_FLAGS"]:
    raise SystemExit(f"generated bf_gpu compile flags lack shader SDK path remap: {gpu_flags}")
if "C_FLAGS" in make_flags and mapping not in make_flags["C_FLAGS"]:
    raise SystemExit(f"generated bf_gpu C compile flags lack shader SDK path remap: {gpu_flags}")
PY
python3 "$TOOLS_DIR/verify-toolchain.py" --emsdk "$emsdk" --rust-root "$rust_root" --em-cache "$em_cache" --sysroot "$sysroot" --python-native "$python_native" --python-native-receipt "$python_native_receipt" \
  --bridge-archive "$rust_staticlib" --bridge-receipt "$bridge_receipt" --bridge-attestation "$bridge_attestation" \
  --profile-preset "$TOOLS_DIR/blender-wasm-gui.cmake" --profile-cache "$build_dir/CMakeCache.txt" --profile-build-dir "$build_dir" \
  --profile-link-command "$build_dir/source/creator/CMakeFiles/blender.dir/link.txt" \
  --profile-dependencies-root "$dependencies_root"
python3 "$TOOLS_DIR/source-content-inventory.py" --source-dir "$source_dir" --assets-manifest "$runtime_assets/MANIFEST.gui.json" --output "$source_inventory"
python3 - "$source_dir" <<'PY'
from pathlib import Path
import sys
source = Path(sys.argv[1])
creator = (source / "source/creator/CMakeLists.txt").read_text(encoding="utf-8")
gpu = (source / "source/blender/gpu/CMakeLists.txt").read_text(encoding="utf-8")
# The emdawnwebgpu port is supplied by configure-level C/C++/linker flags and
# is validated from the generated profile; it is not a creator target option.
required = ("-sERROR_ON_UNDEFINED_SYMBOLS=1", "-sEXIT_RUNTIME=0", "-sPROXY_TO_PTHREAD=1", "-sPTHREAD_POOL_SIZE=8", "-sSTACK_SIZE=16777216", "-sDEFAULT_PTHREAD_STACK_SIZE=4194304", "-sOFFSCREENCANVASES_TO_PTHREAD=#canvas", "-sFORCE_FILESYSTEM=1", "-sEXPORTED_RUNTIME_METHODS=FS,ccall,cwrap,ENV")
missing = [value for value in required if value not in creator]
if missing:
    raise SystemExit(f"GUI creator link profile lacks required options: {missing}")
if "WASMFS" in creator or gpu.count("-Wl,--start-group") != 1 or gpu.count("-Wl,--end-group") != 1:
    raise SystemExit("GUI profile must retain legacy MEMFS and exactly one archive rescan group")
PY
python3 - "$source_inventory" "$source_draft_receipt" "$source_freeze_receipt" "$source_acquisition_receipt" "$rust_staticlib" "$bridge_receipt" "$bridge_attestation" "$REPO_ROOT" "$emsdk" "$hydration_receipt" "$runtime_assets/MANIFEST.gui.json" "$source_dir" <<'PY'
import hashlib
import json
from pathlib import Path
import sys

inventory_path, draft_path, freeze_path, acquisition_path, archive_path, bridge_path, attestation_path, repo, emsdk, hydration_path, assets_manifest, source = map(Path, sys.argv[1:])
def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()
inventory = json.loads(inventory_path.read_text(encoding="utf-8"))
draft = json.loads(draft_path.read_text(encoding="utf-8"))
if draft.get("schema") != "blr-runtime-gui-source-draft-v1" or draft.get("qualification", "").startswith("accepted"):
    raise SystemExit("GUI source receipt is not a recognized pending-freeze draft")
freeze = json.loads(freeze_path.read_text(encoding="utf-8"))
expected_keys = {"schema", "qualification", "blender_base_revision", "patch_sha256", "patch_bytes", "allowlist_sha256", "allowlist", "assets_manifest_sha256", "assets_manifest", "inventory_sha256", "inventory", "draft_receipt_sha256", "draft_receipt", "patch", "source_distribution"}
expected = {
    "schema": "blr-runtime-gui-source-freeze-v1",
    "qualification": "source frozen for build verification; browser qualification separate",
    "blender_base_revision": draft.get("blender_base_revision"),
    "patch_sha256": draft.get("patch_sha256"),
    "patch_bytes": draft.get("patch_bytes"),
    "allowlist_sha256": draft.get("allowlist_sha256"),
    "allowlist": "source-allowlist.json",
    "assets_manifest_sha256": draft.get("assets_manifest_sha256"),
    "assets_manifest": "MANIFEST.gui.json",
    "inventory_sha256": draft.get("inventory_sha256"),
    "inventory": draft.get("inventory"),
    "draft_receipt_sha256": sha(draft_path),
    "draft_receipt": draft_path.name,
    "patch": draft.get("patch"),
    "source_distribution": draft.get("source_distribution"),
}
if set(freeze) != expected_keys or freeze != expected:
    raise SystemExit("GUI source-freeze receipt has an invalid schema or does not bind the draft package")
freeze_root = freeze_path.parent
for name, digest in ((freeze["allowlist"], freeze["allowlist_sha256"]), (freeze["assets_manifest"], freeze["assets_manifest_sha256"])):
    path = freeze_root / name
    if path.is_symlink() or not path.is_file() or sha(path) != digest:
        raise SystemExit(f"GUI source-freeze package file changed: {path}")
packaged_inventory = freeze_root / freeze["inventory"]
if packaged_inventory.is_symlink() or not packaged_inventory.is_file() or json.loads(packaged_inventory.read_text(encoding="utf-8")).get("inventory_sha256") != freeze["inventory_sha256"]:
    raise SystemExit("GUI source-freeze inventory does not match its receipt")
if draft.get("inventory_sha256") != inventory.get("inventory_sha256"):
    raise SystemExit("GUI source bytes differ from the packaged draft inventory")
if draft.get("assets_manifest_sha256") != sha(assets_manifest):
    raise SystemExit("GUI draft and selected runtime assets manifest differ")
acquisition = json.loads(acquisition_path.read_text(encoding="utf-8"))
if acquisition.get("schema") != "blr-blender-gui-source-acquisition-v1" or acquisition.get("draft_patch_sha256") != draft.get("patch_sha256") or acquisition.get("source_freeze_receipt_sha256") != sha(freeze_path) or acquisition.get("source_freeze_receipt_path") != str(freeze_path):
    raise SystemExit("source acquisition receipt differs from packaged draft")
hydration = json.loads(hydration_path.read_text(encoding="utf-8"))
if hydration.get("schema") != "blr-blender-gui-compiled-lfs-hydration-v1" or hydration.get("blender_revision") != json.loads((repo / "web/runtime/pins.json").read_text(encoding="utf-8"))["blender"]["revision"]:
    raise SystemExit("compiled LFS hydration receipt does not match pinned Blender source")
if hydration.get("manifest_sha256") != sha(assets_manifest) or hydration.get("hydrated_file_count") != 195:
    raise SystemExit("compiled LFS hydration receipt differs from staged exact asset set")
for row in hydration.get("files", []):
    path = source / row["path"]
    if path.is_symlink() or not path.is_file() or path.stat().st_size != row["size"] or sha(path) != row["sha256"]:
        raise SystemExit(f"hydrated source file differs from receipt: {path}")
receipt = json.loads(bridge_path.read_text(encoding="utf-8"))
if receipt.get("schema") != "blr-bridge-staticlib-v1":
    raise SystemExit("bridge receipt schema is not current")
record = receipt.get("archive", receipt.get("output", {}))
if record.get("size") != archive_path.stat().st_size or record.get("sha256") != sha(archive_path):
    raise SystemExit("current bridge receipt does not match the selected static archive")
attestation = json.loads(attestation_path.read_text(encoding="utf-8"))
if attestation.get("schema") != "blr-gui-bridge-wasm-build-attestation-v1":
    raise SystemExit("GUI bridge attestation schema mismatch")
attested = attestation.get("archive", {})
recipe_receipt = attestation.get("recipe_receipt", {})
if attested.get("size") != archive_path.stat().st_size or attested.get("sha256") != sha(archive_path):
    raise SystemExit("GUI bridge attestation does not match selected archive")
if Path(recipe_receipt.get("path", "")).resolve() != bridge_path.resolve() or recipe_receipt.get("sha256") != sha(bridge_path):
    raise SystemExit("GUI bridge attestation does not bind current standard build receipt")
bridge_source_sha = sha(repo / "web/bridge/src/lib.rs")
if receipt.get("inputs", {}).get("bridge_lib_rs_sha256") != bridge_source_sha:
    raise SystemExit("GUI bridge archive was built from stale bridge Rust source")
if attestation.get("emsdk", {}).get("source_commit") != json.loads((repo / "web/runtime/pins.json").read_text(encoding="utf-8"))["emscripten"]["emsdk_source_commit"] or Path(attestation.get("emsdk", {}).get("path", "")).resolve() != emsdk.resolve():
    raise SystemExit("GUI bridge attestation does not bind the selected exact SDK")
PY
GUI_SOURCE_FREEZE_RECEIPT="$source_freeze_receipt" GUI_RUST_ROOT="$rust_root" GUI_DEPENDENCIES_ROOT="$dependencies_root" python3 - "$TOOLS_DIR/blender-wasm-gui.cmake" "$source_dir" "$build_dir" "$log" "$em_cache" "$runtime_assets" "$rust_staticlib" "$bridge_receipt" "$host_shader_tool" "$shaderc_include" "$shaderc_libraries" "$tint_include" "$tint_libraries" "$dawn_include" "$spirv_include" "$spirv_libraries" "$abseil_include" "$abseil_libraries" "$port_version" "$port_package_sha512" "$port_script_sha512" "$source_inventory" "$source_draft_receipt" "$source_acquisition_receipt" "$shaderc_receipt" "$tint_receipt" "$python_native_receipt" "$bridge_attestation" "$hydration_receipt" <<'PY'
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

arguments = sys.argv[1:-11]
preset, source, build, log, em_cache, runtime_assets, rust_archive, bridge_receipt = map(Path, arguments[:8])
host_shader_tool, shaderc_include = map(Path, arguments[8:10])
shaderc_libraries = arguments[10]
tint_include = Path(arguments[11])
tint_libraries = arguments[12]
dawn_include, spirv_include = map(Path, arguments[13:15])
spirv_libraries = arguments[15]
abseil_include = Path(arguments[16])
abseil_libraries = arguments[17]
port_version = sys.argv[-11]
port_package_sha512 = sys.argv[-10]
port_script_sha512 = sys.argv[-9]
source_inventory = Path(sys.argv[-8])
source_draft = Path(sys.argv[-7])
source_acquisition = Path(sys.argv[-6])
shaderc_receipt = Path(sys.argv[-5])
tint_receipt = Path(sys.argv[-4])
python_native_receipt = Path(sys.argv[-3])
bridge_attestation = Path(sys.argv[-2])
hydration_receipt = Path(sys.argv[-1])
source_freeze = Path(os.environ["GUI_SOURCE_FREEZE_RECEIPT"])
rust_root = Path(os.environ["GUI_RUST_ROOT"])
dependencies_root = Path(os.environ["GUI_DEPENDENCIES_ROOT"])
def sha(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()
def file_record(path):
    path = Path(path)
    return {"path": str(path), "size": path.stat().st_size, "sha256": sha(path)}
def list_records(value):
    return [file_record(Path(item)) for item in value.split(";")]
def ordered_records(category, value):
    return [{"category": category, "index": index, **record} for index, record in enumerate(list_records(value))]
cache = (build / "CMakeCache.txt").read_text(encoding="utf-8")
def cache_value(key):
    prefix = key + ":"
    return next(line.split("=", 1)[1] for line in cache.splitlines() if line.startswith(prefix))
payload = {
    "schema": "blr-blender-gui-configure-v1",
    "qualification": "provisional: Blender GUI build and browser proof pending",
  "source_path": str(source),
  "build_path": str(build),
    "blender_base_revision": subprocess.check_output(["git", "-C", str(source), "rev-parse", "HEAD"], text=True).strip(),
    "source_status_sha256": hashlib.sha256(subprocess.check_output(["git", "-C", str(source), "status", "--porcelain=v1", "-z"])).hexdigest(),
    "source_content_inventory": file_record(source_inventory),
    "source_content_sha256": json.loads(source_inventory.read_text(encoding="utf-8"))["inventory_sha256"],
    "source_draft_patch_sha256": json.loads(source_draft.read_text(encoding="utf-8"))["patch_sha256"],
    "source_draft_receipt_sha256": sha(source_draft),
    "source_draft_receipt_path": str(source_draft),
    "source_freeze_receipt_sha256": sha(source_freeze),
    "source_freeze_receipt_path": str(source_freeze),
    "source_acquisition_receipt_sha256": sha(source_acquisition),
    "source_acquisition_receipt_path": str(source_acquisition),
    "python_native_receipt_path": str(python_native_receipt),
    "python_native_receipt_sha256": sha(python_native_receipt),
    "python_native_path": cache_value("PYTHON_EXECUTABLE"),
  "sysroot_path": cache_value("CMAKE_PREFIX_PATH"),
  "rust_root_path": str(rust_root),
  "dependencies_root_path": str(dependencies_root),
  "runtime_assets_path": str(runtime_assets),
  "host_shader_tool_path": str(host_shader_tool),
  "shaderc_include_path": str(shaderc_include),
  "tint_include_path": str(tint_include),
  "dawn_include_path": str(dawn_include),
  "spirv_include_path": str(spirv_include),
  "abseil_include_path": str(abseil_include),
    "emsdk_path": str(Path(cache_value("CMAKE_TOOLCHAIN_FILE")).parents[5]),
    "shaderc_receipt_sha256": sha(shaderc_receipt),
    "shaderc_receipt_path": str(shaderc_receipt),
    "tint_receipt_sha256": sha(tint_receipt),
    "tint_receipt_path": str(tint_receipt),
    "preset_sha256": sha(preset),
    "configure_log": file_record(log),
    "em_cache": str(em_cache),
    "runtime_assets_manifest_sha256": sha(runtime_assets / "MANIFEST.gui.json"),
    "runtime_assets_manifest_path": str(runtime_assets / "MANIFEST.gui.json"),
    "compiled_lfs_hydration_receipt_sha256": sha(hydration_receipt),
    "compiled_lfs_hydration_receipt_path": str(hydration_receipt),
    "bridge_archive": file_record(rust_archive),
    "bridge_receipt": file_record(bridge_receipt),
    "bridge_receipt_path": str(bridge_receipt),
    "bridge_receipt_sha256": sha(bridge_receipt),
    "bridge_attestation_path": str(bridge_attestation),
    "bridge_attestation_sha256": sha(bridge_attestation),
    "host_shader_tool": file_record(host_shader_tool),
    "emscripten_port_version": port_version,
    "emdawnwebgpu_package_sha512": port_package_sha512,
    "emdawnwebgpu_script_sha512": port_script_sha512,
    "emdawnwebgpu": {"version": port_version, "package_sha512": port_package_sha512, "script_sha512": port_script_sha512},
    "flags": {"c": cache_value("CMAKE_C_FLAGS"), "cxx": cache_value("CMAKE_CXX_FLAGS"), "link": cache_value("CMAKE_EXE_LINKER_FLAGS")},
  "webgpu_inputs": {
        "shaderc_include": str(shaderc_include), "shaderc_archives": list_records(shaderc_libraries),
        "tint_include": str(tint_include), "tint_archives": list_records(tint_libraries),
        "dawn_include": str(dawn_include), "spirv_include": str(spirv_include),
        "spirv_archives": list_records(spirv_libraries), "abseil_include": str(abseil_include),
        "abseil_archives": list_records(abseil_libraries),
  },
  "webgpu_archive_order": [*ordered_records("shaderc", shaderc_libraries), *ordered_records("tint", tint_libraries), *ordered_records("abseil", abseil_libraries), *ordered_records("spirv-tools", spirv_libraries)],
  "webgpu_archive_count": len(list_records(shaderc_libraries) + list_records(tint_libraries) + list_records(abseil_libraries) + list_records(spirv_libraries)),
}
if payload["webgpu_archive_count"] != 63:
    raise SystemExit("GUI receipt does not contain the exact 63-archive closure")
receipt = Path(str(build) + ".configure-receipt.json")
mode = "w" if receipt.exists() else "x"
with receipt.open(mode, encoding="utf-8") as stream:
    json.dump(payload, stream, indent=2, sort_keys=True)
    stream.write("\n")
print(f"BLENDER_GUI_CONFIGURE_RECEIPT={receipt}")
PY
