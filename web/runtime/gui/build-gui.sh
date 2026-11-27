#!/usr/bin/env bash
set -euo pipefail
umask 077
TOOLS_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$TOOLS_DIR/../../.." && pwd)"
# shellcheck source=web/runtime/path_guard.sh
source "$TOOLS_DIR/../path_guard.sh"

build_dir="" output_dir="" emsdk="" em_cache="" jobs="" log_file=""
while (($#)); do
  case "$1" in
    --build-dir) build_dir="${2:?}"; shift 2 ;;
    --output-dir) output_dir="${2:?}"; shift 2 ;;
    --emsdk) emsdk="${2:?}"; shift 2 ;;
    --em-cache) em_cache="${2:?}"; shift 2 ;;
    --jobs) jobs="${2:?}"; shift 2 ;;
    --log-file) log_file="${2:?}"; shift 2 ;;
    -h|--help) printf '%s\n' 'Usage: build-gui.sh --build-dir DIR --output-dir ABSENT_DIR --emsdk DIR --em-cache DIR --jobs N [--log-file ABSENT_FILE]'; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; exit 2 ;;
  esac
done
for name in build_dir output_dir emsdk em_cache jobs; do
  [[ -n "${!name}" ]] || { printf 'missing required input: %s\n' "$name" >&2; exit 2; }
done
[[ "$build_dir" = /* && "$output_dir" = /* && "$emsdk" = /* && "$em_cache" = /* ]] || { echo 'all path arguments must be absolute' >&2; exit 2; }
if [[ -n "$log_file" ]]; then
  [[ "$log_file" = /* ]] || { echo '--log-file must be an absolute path' >&2; exit 2; }
fi
[[ "$jobs" =~ ^[1-9][0-9]*$ ]] || { echo '--jobs must be a positive integer allocated by the coordinator' >&2; exit 2; }
[[ -f "$build_dir/Makefile" && -f "$build_dir/CMakeCache.txt" ]] || { echo 'build-dir is not a configured CMake tree' >&2; exit 2; }
[[ ! -e "$output_dir" && ! -L "$output_dir" ]] || { echo 'output-dir must be absent' >&2; exit 2; }
build_dir="$(realpath -e -- "$build_dir")"
emsdk="$(realpath -e -- "$emsdk")"
em_cache="$(realpath -e -- "$em_cache")"
output_dir="$(realpath -m -- "$output_dir")"
for path in "$build_dir" "$output_dir" "$emsdk" "$em_cache"; do
  case "$path/" in "$REPO_ROOT/"*) printf 'GUI build path must stay outside the checkout: %s\n' "$path" >&2; exit 2 ;; esac
done
sdk_cache="$(realpath -e -- "$emsdk/upstream/emscripten/cache")"
case "$em_cache/" in "$sdk_cache/"*) echo 'em-cache must not be the SDK cache or its child' >&2; exit 2 ;; esac
case "$sdk_cache/" in "$em_cache/"*) echo 'em-cache must not contain the SDK cache' >&2; exit 2 ;; esac
configure_receipt="${build_dir}.configure-receipt.json"
[[ -f "$configure_receipt" ]] || { echo "configure receipt missing: $configure_receipt" >&2; exit 2; }
recorded_recipe="$(python3 - "$configure_receipt" <<'PY'
import json
import sys
print(json.load(open(sys.argv[1], encoding="utf-8")).get("recipe_fingerprint_sha256", ""))
PY
)"
python3 "$TOOLS_DIR/../recipe_identity.py" verify gui "$recorded_recipe" "$TOOLS_DIR/.." || exit 2
source_dir="$(sed -n 's/^CMAKE_HOME_DIRECTORY:INTERNAL=//p' "$build_dir/CMakeCache.txt")"
source_dir="$(realpath -e -- "$source_dir")"
base_revision="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["blender"]["revision"])' "$TOOLS_DIR/../pins.json")"
[[ -n "$source_dir" && "$(git -C "$source_dir" rev-parse HEAD)" = "$base_revision" ]] || { echo 'configured source does not match the pinned Blender base revision' >&2; exit 1; }
output_dir="$(blr_runtime_require_outside_checkout "$output_dir" output-dir "$REPO_ROOT")"
log="${log_file:-$(dirname "$output_dir")/build-gui.log}"
[[ "$log" = /* ]] || { echo 'build log path must be absolute' >&2; exit 2; }
log="$(realpath -m -- "$log")"
[[ ! -e "$log" && ! -L "$log" ]] || { echo "build log already exists: $log" >&2; exit 2; }
python3 - "$output_dir" "$log" "$configure_receipt" "$REPO_ROOT" "$source_dir" "$build_dir" <<'PY'
import json
from pathlib import Path
import shlex
import sys

output, log, receipt_path, checkout, source, build = (Path(value).resolve() for value in sys.argv[1:])
metadata = json.loads(receipt_path.read_text(encoding="utf-8"))
if metadata.get("source_path") != str(source) or metadata.get("build_path") != str(build):
    raise SystemExit("configure receipt does not identify the selected GUI source and build directories")
protected = [
    metadata["source_path"], metadata["build_path"], metadata["emsdk_path"], metadata["sysroot_path"],
    metadata["rust_root_path"], metadata["dependencies_root_path"], metadata["runtime_assets_path"],
    metadata["python_native_path"], metadata["python_native_receipt_path"],
    metadata["em_cache"], metadata["runtime_assets_manifest_path"], metadata["bridge_archive"]["path"],
    metadata["bridge_receipt"]["path"], metadata["bridge_attestation_path"],
    metadata["host_shader_tool_path"], metadata["shaderc_include_path"], metadata["tint_include_path"],
    metadata["dawn_include_path"], metadata["spirv_include_path"], metadata["abseil_include_path"],
    metadata["compiled_lfs_hydration_receipt_path"], metadata["source_draft_receipt_path"],
    metadata["source_freeze_receipt_path"],
    metadata["source_acquisition_receipt_path"], metadata["shaderc_receipt_path"], metadata["tint_receipt_path"],
    *[row["path"] for row in metadata["webgpu_archive_order"]],
]
protected = [Path(value).resolve() for value in protected] + [checkout]
for output_name, output_path in (("output-dir", output), ("build-log", log)):
    for input_path in protected:
        if output_path == input_path or output_path in input_path.parents or input_path in output_path.parents:
            raise SystemExit(f"{output_name} overlaps a protected GUI input: {input_path}")
if output == log or output in log.parents or log in output.parents:
    raise SystemExit("build output and log paths must be disjoint")
PY
python3 "$TOOLS_DIR/verify-gui-assets.py" --runtime-assets "$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["runtime_assets_path"])' "$configure_receipt")"
cache_value() { sed -n "s/^$1:[A-Z_]*=//p" "$build_dir/CMakeCache.txt"; }
expect_cache() {
  local key="$1" expected="$2" actual
  actual="$(cache_value "$key")"
  [[ "$actual" = "$expected" ]] || { printf 'unexpected GUI cache value %s=%s\n' "$key" "$actual" >&2; exit 1; }
}
expect_cache WITH_HEADLESS OFF
expect_cache WITH_GHOST_WEB ON
expect_cache WITH_GHOST_SDL OFF
expect_cache WITH_GHOST_X11 OFF
expect_cache WITH_GHOST_WAYLAND OFF
expect_cache WITH_WEBGPU_BACKEND ON
expect_cache WITH_OPENGL_BACKEND OFF
expect_cache WITH_VULKAN_BACKEND OFF
expect_cache CMAKE_BUILD_TYPE Release
grep -Fq -- '--use-port=emdawnwebgpu' "$build_dir/CMakeCache.txt" || { echo 'CMake cache lacks emdawnwebgpu flags' >&2; exit 1; }
grep -Fq -- '-sERROR_ON_UNDEFINED_SYMBOLS=1' "$build_dir/CMakeCache.txt" || { echo 'strict undefined-symbol check missing from cache' >&2; exit 1; }
python3 - "$build_dir" "$configure_receipt" <<'PY'
import json
from pathlib import Path
import shlex
import sys

build = Path(sys.argv[1])
receipt = json.loads(Path(sys.argv[2]).read_text(encoding="utf-8"))
dependencies = receipt["dependencies_root_path"]
mapping = f"-ffile-prefix-map={dependencies}=/blr-shader-dependencies"
cache_values = {}
for line in (build / "CMakeCache.txt").read_text(encoding="utf-8").splitlines():
    key, separator, value = line.partition("=")
    if separator and key.split(":", 1)[0] in ("CMAKE_C_FLAGS", "CMAKE_CXX_FLAGS"):
        cache_values[key.split(":", 1)[0]] = shlex.split(value)
for key in ("CMAKE_C_FLAGS", "CMAKE_CXX_FLAGS"):
    if mapping not in cache_values.get(key, []):
        raise SystemExit(f"effective GUI {key} lost shader SDK path remap")
gpu_flags = build / "source/blender/gpu/CMakeFiles/bf_gpu.dir/flags.make"
make_flags = {}
if not gpu_flags.is_file():
    raise SystemExit(f"effective bf_gpu compile flags are missing: {gpu_flags}")
for line in gpu_flags.read_text(encoding="utf-8").splitlines():
    key, separator, value = line.partition("=")
    if separator and key.strip() in ("C_FLAGS", "CXX_FLAGS"):
        make_flags[key.strip()] = shlex.split(value)
if not make_flags.get("CXX_FLAGS") or mapping not in make_flags["CXX_FLAGS"]:
    raise SystemExit("effective bf_gpu compile flags lost shader SDK path remap")
if "C_FLAGS" in make_flags and mapping not in make_flags["C_FLAGS"]:
    raise SystemExit("effective bf_gpu C compile flags lost shader SDK path remap")
PY

mkdir -p "$(dirname "$output_dir")" "$(dirname "$log")"
python3 - "$source_dir" "$configure_receipt" "$em_cache" "$TOOLS_DIR/source-content-inventory.py" "$emsdk" <<'PY'
import hashlib
import json
from pathlib import Path
import subprocess
import sys
source, receipt = map(Path, sys.argv[1:3])
metadata = json.loads(receipt.read_text(encoding="utf-8"))
if metadata["em_cache"] != str(Path(sys.argv[3]).resolve()):
    raise SystemExit("build EM_CACHE differs from configure receipt")
if metadata["emsdk_path"] != str(Path(sys.argv[5]).resolve()):
    raise SystemExit("build Emscripten SDK differs from configure receipt")
expected = metadata["source_status_sha256"]
actual = hashlib.sha256(subprocess.check_output(["git", "-C", str(source), "status", "--porcelain=v1", "-z"])).hexdigest()
if actual != expected:
    raise SystemExit("Blender source status changed after GUI configure")
inventory_tool = Path(sys.argv[4])
inventory = json.loads(subprocess.check_output([sys.executable, str(inventory_tool), "--source-dir", str(source), "--assets-manifest", metadata["runtime_assets_manifest_path"]], text=True))
if inventory["inventory_sha256"] != metadata.get("source_content_sha256"):
    raise SystemExit("Blender source content changed after GUI configure")
if hashlib.sha256(Path(metadata["source_freeze_receipt_path"]).read_bytes()).hexdigest() != metadata["source_freeze_receipt_sha256"]:
    raise SystemExit("GUI source-freeze receipt changed after configure")
PY
python3 - "$source_dir" "$configure_receipt" "$em_cache" "$emsdk" "$TOOLS_DIR/source-content-inventory.py" <<'PY'
import hashlib
import json
from pathlib import Path
import subprocess
import sys

source, receipt_path = map(Path, sys.argv[1:3])
metadata = json.loads(receipt_path.read_text(encoding="utf-8"))
def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()
def file_record(path):
    path = Path(path)
    return {"path": str(path), "size": path.stat().st_size, "sha256": sha(path)}
if metadata["em_cache"] != str(Path(sys.argv[3]).resolve()) or metadata["emsdk_path"] != str(Path(sys.argv[4]).resolve()):
    raise SystemExit("build SDK or EM_CACHE differs from configure receipt")
if hashlib.sha256(subprocess.check_output(["git", "-C", str(source), "status", "--porcelain=v1", "-z"])).hexdigest() != metadata["source_status_sha256"]:
    raise SystemExit("Blender source status changed after GUI configure")
inventory_tool = Path(sys.argv[5])
inventory = json.loads(subprocess.check_output([sys.executable, str(inventory_tool), "--source-dir", str(source), "--assets-manifest", metadata["runtime_assets_manifest_path"]], text=True))
if inventory["inventory_sha256"] != metadata["source_content_sha256"]:
    raise SystemExit("Blender source content changed after GUI configure")
for key, digest_key in (
    ("bridge_receipt_path", "bridge_receipt_sha256"),
    ("bridge_attestation_path", "bridge_attestation_sha256"),
    ("compiled_lfs_hydration_receipt_path", "compiled_lfs_hydration_receipt_sha256"),
    ("source_draft_receipt_path", "source_draft_receipt_sha256"),
    ("source_freeze_receipt_path", "source_freeze_receipt_sha256"),
    ("source_acquisition_receipt_path", "source_acquisition_receipt_sha256"),
    ("shaderc_receipt_path", "shaderc_receipt_sha256"),
    ("tint_receipt_path", "tint_receipt_sha256"),
    ("runtime_assets_manifest_path", "runtime_assets_manifest_sha256"),
):
    if sha(metadata[key]) != metadata[digest_key]:
        raise SystemExit(f"GUI configure input changed after configure: {key}")
if file_record(metadata["bridge_archive"]["path"]) != metadata["bridge_archive"]:
    raise SystemExit("current bridge archive changed after GUI configure")
if file_record(metadata["host_shader_tool"]["path"]) != metadata["host_shader_tool"]:
    raise SystemExit("host shader tool changed after GUI configure")
hydration = json.loads(Path(metadata["compiled_lfs_hydration_receipt_path"]).read_text(encoding="utf-8"))
for row in hydration.get("files", []):
    path = source / row["path"]
    if path.is_symlink() or not path.is_file() or path.stat().st_size != row["size"] or sha(path) != row["sha256"]:
        raise SystemExit(f"hydrated Blender source changed after configure: {path}")
archives = metadata.get("webgpu_archive_order", [])
if metadata.get("webgpu_archive_count") != 63 or len(archives) != 63 or len({row["path"] for row in archives}) != 63:
    raise SystemExit("configured WebGPU link input is not the exact unique 63-archive closure")
for row in archives:
    path = Path(row["path"])
    if path.is_symlink() or not path.is_file() or path.stat().st_size != row["size"] or sha(path) != row["sha256"]:
        raise SystemExit(f"WebGPU archive changed after configure: {path}")
PY
python3 "$TOOLS_DIR/verify-toolchain.py" --emsdk "$emsdk" --rust-root "$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["rust_root_path"])' "$configure_receipt")" --em-cache "$em_cache" \
  --sysroot "$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["sysroot_path"])' "$configure_receipt")" \
  --python-native "$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["python_native_path"])' "$configure_receipt")" \
  --python-native-receipt "$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["python_native_receipt_path"])' "$configure_receipt")" \
  --bridge-archive "$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["bridge_archive"]["path"])' "$configure_receipt")" \
  --bridge-receipt "$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["bridge_receipt"]["path"])' "$configure_receipt")" \
  --bridge-attestation "$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["bridge_attestation_path"])' "$configure_receipt")" \
  --profile-preset "$TOOLS_DIR/blender-wasm-gui.cmake" --profile-cache "$build_dir/CMakeCache.txt" \
  --profile-build-dir "$build_dir" --profile-link-command "$build_dir/source/creator/CMakeFiles/blender.dir/link.txt" \
  --profile-dependencies-root "$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["dependencies_root_path"])' "$configure_receipt")"
# shellcheck source=/dev/null
source "$emsdk/emsdk_env.sh" >/dev/null
export EM_CONFIG="$emsdk/.emscripten"
export EM_CACHE="$em_cache"
[[ "$(realpath -e -- "$(em-config CACHE)")" = "$em_cache" ]] || { echo 'effective Emscripten cache is not the isolated GUI cache' >&2; exit 1; }
expected_node="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["emscripten"]["node_version"])' "$TOOLS_DIR/../pins.json")"
node_dir="${expected_node#v}_64bit"
node="$emsdk/node/$node_dir/bin/node"
[[ -x "$node" && "$("$node" --version)" = "$expected_node" ]] || { echo 'pinned Emscripten Node is unavailable or has the wrong version' >&2; exit 1; }
if PATH="$(dirname -- "$node"):$PATH" cmake --build "$build_dir" --target blender --parallel "$jobs" > "$log" 2>&1; then
  :
else
  rc=$?
  tail -n 120 "$log" >&2
  exit "$rc"
fi
[[ -s "$build_dir/bin/blender.js" && -s "$build_dir/bin/blender.wasm" ]] || { echo 'GUI build returned without JavaScript and Wasm outputs' >&2; exit 1; }
mkdir -m 700 "$output_dir"
cp -- "$build_dir/bin/blender.js" "$build_dir/bin/blender.wasm" "$output_dir/"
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
process.stdout.write(JSON.stringify({tool:'node',node_version:process.version,zlib_version:process.versions.zlib,level:9,mtime:0,command:'node zlib.gzipSync(level=9,mtime=0)',raw_sha256:digest(raw),gzip_sha256:digest(first)})+'\n');
NODE
)"
python3 - "$output_dir" "$compression_json" "$expected_node" <<'PY'
import gzip
import hashlib
import json
from pathlib import Path
import sys
root = Path(sys.argv[1])
compression = json.loads(sys.argv[2])
expected_node = sys.argv[3]
files = {}
for name in ("blender.js", "blender.wasm", "blender.wasm.gz"):
    data = (root / name).read_bytes()
    if not data:
        raise SystemExit(f"empty GUI runtime output: {name}")
    files[name] = {"size": len(data), "sha256": hashlib.sha256(data).hexdigest()}
if files["blender.wasm.gz"]["size"] >= 100 * 1024 * 1024:
    raise SystemExit("GUI gzip must remain below the regular GitHub file limit")
if gzip.decompress((root / "blender.wasm.gz").read_bytes()) != (root / "blender.wasm").read_bytes():
    raise SystemExit("GUI gzip does not expand to the exact raw Wasm bytes")
if compression["raw_sha256"] != files["blender.wasm"]["sha256"] or compression["gzip_sha256"] != files["blender.wasm.gz"]["sha256"]:
    raise SystemExit("pinned Node compression attestation differs from output hashes")
if compression["node_version"] != expected_node:
    raise SystemExit(f"gzip did not use pinned Emscripten Node {expected_node}")
payload = {"schema":"blr-runtime-input-v1", "files":files, "compression":compression}
with (root / "runtime-input.json").open("x", encoding="utf-8") as stream:
    json.dump(payload, stream, indent=2, sort_keys=True)
    stream.write("\n")
PY
python3 - "$source_dir" "$build_dir" "$output_dir" "$log" "$configure_receipt" "$TOOLS_DIR/source-content-inventory.py" "$node" "$em_cache" "$TOOLS_DIR/build-gui.sh" <<'PY'
import hashlib
import json
from pathlib import Path
import subprocess
import sys

source, build, output, log, configure_receipt, inventory_tool, node, em_cache, build_script = map(Path, sys.argv[1:])
def sha(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()
configure_metadata = json.loads(configure_receipt.read_text(encoding="utf-8"))
source_inventory = json.loads(subprocess.check_output([sys.executable, str(inventory_tool), "--source-dir", str(source), "--assets-manifest", configure_metadata["runtime_assets_manifest_path"]], text=True))
subprocess.run([
    sys.executable, str(inventory_tool.with_name("verify-toolchain.py")),
    "--emsdk", configure_metadata["emsdk_path"], "--rust-root", configure_metadata["rust_root_path"], "--em-cache", configure_metadata["em_cache"],
    "--sysroot", configure_metadata["sysroot_path"], "--python-native", configure_metadata["python_native_path"],
    "--python-native-receipt", configure_metadata["python_native_receipt_path"],
    "--bridge-archive", configure_metadata["bridge_archive"]["path"],
    "--bridge-receipt", configure_metadata["bridge_receipt"]["path"],
    "--bridge-attestation", configure_metadata["bridge_attestation_path"],
    "--profile-preset", str(inventory_tool.with_name("blender-wasm-gui.cmake")),
    "--profile-cache", str(build / "CMakeCache.txt"), "--profile-build-dir", str(build),
    "--profile-link-command", str(build / "source/creator/CMakeFiles/blender.dir/link.txt"),
    "--profile-dependencies-root", configure_metadata["dependencies_root_path"],
], check=True)
if configure_metadata.get("em_cache") != str(em_cache):
    raise SystemExit("build EM_CACHE differs from configure receipt")
bridge_archive = Path(configure_metadata["bridge_archive"]["path"])
bridge_receipt = Path(configure_metadata["bridge_receipt"]["path"])
def file_record(path):
    return {"path":str(path),"size":path.stat().st_size,"sha256":sha(path)}
if file_record(bridge_archive) != configure_metadata["bridge_archive"]:
    raise SystemExit("current bridge archive changed after GUI configure")
if sha(bridge_receipt) != configure_metadata["bridge_receipt"]["sha256"]:
    raise SystemExit("current bridge receipt changed after GUI configure")
if sha(Path(configure_metadata["bridge_attestation_path"])) != configure_metadata["bridge_attestation_sha256"]:
    raise SystemExit("GUI bridge build attestation changed after configure")
if sha(Path(configure_metadata["compiled_lfs_hydration_receipt_path"])) != configure_metadata["compiled_lfs_hydration_receipt_sha256"]:
    raise SystemExit("compiled LFS hydration receipt changed after configure")
if sha(Path(configure_metadata["source_draft_receipt_path"])) != configure_metadata["source_draft_receipt_sha256"]:
    raise SystemExit("GUI draft source receipt changed after configure")
if sha(Path(configure_metadata["source_freeze_receipt_path"])) != configure_metadata["source_freeze_receipt_sha256"]:
    raise SystemExit("GUI source-freeze receipt changed after configure")
if sha(Path(configure_metadata["source_acquisition_receipt_path"])) != configure_metadata["source_acquisition_receipt_sha256"]:
    raise SystemExit("GUI source acquisition receipt changed after configure")
if sha(Path(configure_metadata["shaderc_receipt_path"])) != configure_metadata["shaderc_receipt_sha256"] or sha(Path(configure_metadata["tint_receipt_path"])) != configure_metadata["tint_receipt_sha256"]:
    raise SystemExit("WebGPU dependency receipt changed after configure")
if sha(Path(configure_metadata["runtime_assets_manifest_path"])) != configure_metadata["runtime_assets_manifest_sha256"]:
    raise SystemExit("staged GUI asset manifest changed after configure")
archives = configure_metadata.get("webgpu_archive_order", [])
if len(archives) != 63 or len({row["path"] for row in archives}) != 63:
    raise SystemExit("configured WebGPU link input is not the exact unique 63-archive closure")
for row in archives:
    path = Path(row["path"])
    if path.is_symlink() or not path.is_file() or path.stat().st_size != row["size"] or sha(path) != row["sha256"]:
        raise SystemExit(f"WebGPU archive changed after configure: {path}")
if source_inventory["inventory_sha256"] != configure_metadata.get("source_content_sha256"):
    raise SystemExit("GUI source content changed after configure")
archive_records = [
    {"group": row["category"], "index": row["index"], "path": row["path"], "size_bytes": row["size"], "sha256": row["sha256"]}
    for row in archives
]
bridge_record = file_record(bridge_archive)
payload = {
    "schema": "blr-blender-gui-build-v2",
    "source_revision": subprocess.check_output(["git", "-C", str(source), "rev-parse", "HEAD"], text=True).strip(),
    "source_inventory_sha256": source_inventory["inventory_sha256"],
    "source_patch_sha256": configure_metadata["source_draft_patch_sha256"],
    "source_draft_receipt_sha256": configure_metadata["source_draft_receipt_sha256"],
    "source_acquisition_receipt_sha256": configure_metadata["source_acquisition_receipt_sha256"],
    "configure_receipt_sha256": sha(configure_receipt),
    "bridge_archive_sha256": bridge_record["sha256"],
    "bridge_archive_size_bytes": bridge_record["size"],
    "bridge_receipt_sha256": sha(bridge_receipt),
    "bridge_attestation_sha256": configure_metadata["bridge_attestation_sha256"],
    "runtime_assets_manifest_sha256": configure_metadata["runtime_assets_manifest_sha256"],
    "compiled_lfs_hydration_receipt_sha256": configure_metadata["compiled_lfs_hydration_receipt_sha256"],
    "webgpu_archives": archive_records,
    "archive_count": configure_metadata["webgpu_archive_count"],
    "emdawnwebgpu": configure_metadata["emdawnwebgpu"],
    "build_script_sha256": sha(build_script),
    "recipe_fingerprint_sha256": configure_metadata["recipe_fingerprint_sha256"],
    "build_log": {"size_bytes":log.stat().st_size,"sha256":sha(log)},
    "outputs": {name: {"size_bytes": (output / name).stat().st_size, "sha256": sha(output / name)} for name in ("blender.js", "blender.wasm", "blender.wasm.gz", "runtime-input.json")},
}
required = {
    "schema", "source_revision", "source_inventory_sha256", "source_patch_sha256",
    "source_draft_receipt_sha256", "source_acquisition_receipt_sha256", "configure_receipt_sha256",
    "bridge_archive_sha256", "bridge_archive_size_bytes", "bridge_receipt_sha256",
    "bridge_attestation_sha256", "runtime_assets_manifest_sha256", "compiled_lfs_hydration_receipt_sha256",
    "webgpu_archives", "archive_count", "emdawnwebgpu", "build_script_sha256", "recipe_fingerprint_sha256", "build_log", "outputs",
}
if set(payload) != required:
    raise SystemExit(f"GUI build receipt fields differ from the accepted assembler contract: {sorted(set(payload) ^ required)}")
with Path(str(output) + ".build-receipt.json").open("x", encoding="utf-8") as stream:
    json.dump(payload, stream, indent=2, sort_keys=True)
    stream.write("\n")
print(json.dumps(payload, sort_keys=True))
PY
