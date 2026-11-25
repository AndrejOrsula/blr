#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
# shellcheck source=web/runtime/path_guard.sh
source "$SCRIPT_DIR/path_guard.sh"
cache_root=""
emsdk=""
rust_root=""
sysroot=""
jobs=4
resume=0
build_id=main
while (($#)); do
  case "$1" in
    --cache-root) cache_root="${2:?}"; shift 2 ;;
    --emsdk) emsdk="${2:?}"; shift 2 ;;
    --rust-root) rust_root="${2:?}"; shift 2 ;;
    --sysroot) sysroot="${2:?}"; shift 2 ;;
    --jobs) jobs="${2:?}"; shift 2 ;;
    --resume) resume=1; shift ;;
    --build-id) build_id="${2:?}"; shift 2 ;;
    -h|--help)
      printf '%s\n' 'Usage: build-bridge-staticlib.sh --cache-root DIR --emsdk DIR --rust-root DIR --sysroot DIR [--jobs 1..4] [--resume]'
      exit 0
      ;;
    *) printf 'unknown option: %s\n' "$1" >&2; exit 2 ;;
  esac
done
[[ "$build_id" =~ ^[a-zA-Z0-9][a-zA-Z0-9._-]*$ ]] || { echo 'build-id must be a simple identifier' >&2; exit 2; }
[[ -n "$cache_root" && -n "$emsdk" && -n "$rust_root" && -n "$sysroot" ]] || { echo 'all input roots are required' >&2; exit 2; }
for path in "$cache_root" "$emsdk" "$rust_root" "$sysroot"; do [[ "$path" = /* ]] || { echo 'all input roots must be absolute' >&2; exit 2; }; done
[[ "$jobs" =~ ^[1-4]$ ]] || { echo 'jobs must be between 1 and 4' >&2; exit 2; }
[[ -f "$cache_root/.blr-runtime-cache-v1" ]] || { echo 'cache root must be initialized by runtime dependency acquisition' >&2; exit 2; }
cache_root="$(blr_runtime_require_outside_checkout "$cache_root" cache-root "$REPO_ROOT")"
emsdk="$(realpath -e -- "$emsdk")"
rust_root="$(realpath -e -- "$rust_root")"
sysroot="$(realpath -e -- "$sysroot")"
blr_runtime_require_disjoint "$cache_root" cache-root "$emsdk" emsdk
blr_runtime_require_disjoint "$cache_root" cache-root "$rust_root" rust-root
case "$sysroot/" in "$cache_root/"*) ;; *) echo 'sysroot must resolve inside the explicitly owned cache root' >&2; exit 2;; esac
[[ "$sysroot" != "$cache_root" ]] || { echo 'sysroot cannot be the cache root itself' >&2; exit 2; }
em_cache="${EM_CACHE:-}"
[[ "$em_cache" = /* && -d "$em_cache" && -w "$em_cache" ]] || { echo 'EM_CACHE must name an existing writable absolute directory' >&2; exit 2; }
em_cache="$(realpath -e -- "$em_cache")"
blr_runtime_require_disjoint "$cache_root" cache-root "$em_cache" em-cache
blr_runtime_require_disjoint "$emsdk" emsdk "$em_cache" em-cache
blr_runtime_require_disjoint "$rust_root" rust-root "$em_cache" em-cache
[[ -x "$rust_root/bin/rustc" && -x "$rust_root/bin/cargo" && -d "$rust_root/lib/rustlib/src/rust/library" ]] || {
  echo 'rust-root must contain pinned rustc/cargo and rust-src' >&2
  exit 2
}
[[ -f "$emsdk/emsdk_env.sh" && -f "$sysroot/include/python3.13/pyconfig.h" && -f "$sysroot/lib/libpython3.13.a" ]] || {
  echo 'emsdk or CPython sysroot input is incomplete' >&2
  exit 2
}
rustc_version="$("$rust_root/bin/rustc" --version)"
cargo_version="$("$rust_root/bin/cargo" --version)"
expected_rustc_version="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["rust"]["rustc_version"])' "$SCRIPT_DIR/pins.json")"
expected_cargo_version="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["rust"]["cargo_version"])' "$SCRIPT_DIR/pins.json")"
[[ "$rustc_version" = "rustc $expected_rustc_version" ]] || { printf 'unexpected rustc: %s\n' "$rustc_version" >&2; exit 1; }
[[ "$cargo_version" = "cargo $expected_cargo_version" ]] || { printf 'unexpected cargo: %s\n' "$cargo_version" >&2; exit 1; }
export EMSDK_QUIET=1
# shellcheck source=web/runtime/activate-emsdk.sh
source "$SCRIPT_DIR/activate-emsdk.sh"
blr_activate_emsdk "$emsdk" "$em_cache" >/dev/null

suffix=""
[[ "$build_id" = main ]] || suffix="-$build_id"
config="$cache_root/pyo3-wasm-cpython-config$suffix.txt"
cargo_home="$cache_root/cargo-home"
target_dir="$cache_root/rust-target$suffix"
if [[ -e "$config" || -e "$target_dir" ]]; then
  (( resume )) || { echo 'Cargo outputs already exist; pass --resume only for this private incomplete build' >&2; exit 2; }
  [[ ! -e "$cache_root/bridge-staticlib-receipt$suffix.json" ]] || { echo 'final bridge receipt already exists; refusing to resume' >&2; exit 2; }
fi
config_tmp="$config.expected"
[[ ! -e "$config_tmp" ]] || { echo "refusing to overwrite temporary config: $config_tmp" >&2; exit 2; }
cat > "$config_tmp" <<EOF
implementation=CPython
version=3.13
shared=false
target_abi=CPython-abi3-3.10
lib_name=python3.13
lib_dir=$sysroot/lib
pointer_width=32
suppress_build_script_link_lines=true
EOF
if (( resume )); then
  cmp -s "$config" "$config_tmp" || { echo 'existing PyO3 config differs from requested configuration' >&2; exit 2; }
  rm -- "$config_tmp"
else
  mv -- "$config_tmp" "$config"
fi

mkdir -p "$cargo_home"
export CARGO_HOME="$cargo_home"
export CARGO_TARGET_DIR="$target_dir"
export CARGO_BUILD_JOBS="$jobs"
export CARGO_PROFILE_RELEASE_PANIC=abort
export CARGO_NET_OFFLINE=false
export RUSTC="$rust_root/bin/rustc"
export RUSTC_WRAPPER=
export RUSTC_WORKSPACE_WRAPPER=
export PYO3_CONFIG_FILE="$config"
export CFLAGS_wasm32_unknown_emscripten='-pthread -fexceptions'
export CXXFLAGS_wasm32_unknown_emscripten='-pthread -fexceptions'
rustflags=(
  -C 'target-feature=+atomics,+bulk-memory,+mutable-globals'
  -C panic=abort
  "--remap-path-prefix=$REPO_ROOT=/blr"
  "--remap-path-prefix=$cache_root=/build"
  "--remap-path-prefix=$rust_root=/rust"
)
printf -v encoded_rustflags '%s\037' "${rustflags[@]}"
export CARGO_ENCODED_RUSTFLAGS="${encoded_rustflags%$'\037'}"
unset RUSTFLAGS
unset BLR_SYS_EMBED_NOPIE BLR_SYS_PYLIB_DIR PYO3_CROSS_PYTHON_VERSION PYO3_CROSS_PYTHON_IMPLEMENTATION PYO3_NO_PYTHON

manifest="$REPO_ROOT/web/bridge/Cargo.toml"
"$rust_root/bin/cargo" fetch --manifest-path "$manifest" --locked
"$rust_root/bin/cargo" fetch --manifest-path "$rust_root/lib/rustlib/src/rust/library/Cargo.toml" --locked
export CARGO_NET_OFFLINE=true
log="$cache_root/bridge-staticlib-build$suffix.log"
if "$rust_root/bin/cargo" build --manifest-path "$manifest" --lib --release \
  --target wasm32-unknown-emscripten --locked --offline -Z build-std=std,panic_abort > "$log" 2>&1; then
  :
else
  rc=$?
  tail -n 100 "$log" >&2
  exit "$rc"
fi
archive="$target_dir/wasm32-unknown-emscripten/release/libblr_browser_scene_bridge.a"
[[ -s "$archive" ]] || { echo 'bridge static library missing after cargo success' >&2; exit 1; }
llvm_nm="$emsdk/upstream/bin/llvm-nm"
[[ -x "$llvm_nm" ]] || { echo "llvm-nm is missing: $llvm_nm" >&2; exit 1; }
symbols="$cache_root/bridge-staticlib-symbols$suffix.txt"
"$llvm_nm" --defined-only "$archive" > "$symbols"
grep -Eq ' T blr_browser_probe_register$' "$symbols"
grep -Eq ' T PyInit__blr_browser_probe$' "$symbols"
python3 - "$archive" "$manifest" "$cache_root/bridge-staticlib-receipt$suffix.json" "$SCRIPT_DIR/pins.json" "$rust_root" "$emsdk" <<'PY'
import hashlib
import importlib.util
import json
import pathlib
import subprocess
import sys

archive, manifest, output, pin_path, rust_root, emsdk = map(pathlib.Path, sys.argv[1:])
lock = manifest.with_name("Cargo.lock")
lib = manifest.parent / "src/lib.rs"
rust_library_lock = rust_root / "lib/rustlib/src/rust/library/Cargo.lock"
p = json.loads(pin_path.read_text())
spec = importlib.util.spec_from_file_location(
    "runtime_verifier", pin_path.parent / "verify-dependencies.py"
)
if not (spec and spec.loader):
    raise SystemExit("cannot load runtime dependency identity helpers")
verifier = importlib.util.module_from_spec(spec)
spec.loader.exec_module(verifier)
source_closure = subprocess.check_output(
    [sys.executable, str(pin_path.parent / "verify-dependencies.py"), "--source-closure-sha256"],
    text=True,
).strip()
def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()
payload = {
    "schema": "blr-bridge-staticlib-v1",
    "archive": {"size": archive.stat().st_size, "sha256": digest(archive)},
    "inputs": {
        "build_script_sha256": digest(pin_path.parent / "build-bridge-staticlib.sh"),
        "bridge_cargo_toml_sha256": digest(manifest),
        "bridge_cargo_lock_sha256": digest(lock),
        "bridge_lib_rs_sha256": digest(lib),
        "rust_library_cargo_lock_sha256": digest(rust_library_lock),
        "workspace_production_sources_sha256": source_closure,
    },
    "toolchain": {
        # Tree hashes and the SDK path are observed from the trees this build used; the
        # verifier compares them with its own observation and with the pins.
        **verifier.observed_bridge_toolchain(emsdk, rust_root, p),
        "rustc_commit": p["rust"]["rustc_commit"],
        "emsdk_source_commit": p["emscripten"]["emsdk_source_commit"],
        "resolved_sdk_commit": p["emscripten"]["resolved_sdk_commit"],
        "llvm_commit": p["emscripten"]["llvm_commit"],
    },
}
with output.open("x", encoding="utf-8") as stream:
    json.dump(payload, stream, indent=2)
    stream.write("\n")
print(json.dumps(payload, sort_keys=True))
PY
printf 'BRIDGE_STATICLIB_OK archive=%s receipt=%s\n' "$archive" "$cache_root/bridge-staticlib-receipt$suffix.json"
