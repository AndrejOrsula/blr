#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
source "$SCRIPT_DIR/path_guard.sh"
cache_root=""
emsdk=""
sysroot=""
jobs=4
native_only=0
build_id=main
while (($#)); do
  case "$1" in
    --cache-root) cache_root="${2:?}"; shift 2 ;;
    --emsdk) emsdk="${2:?}"; shift 2 ;;
    --sysroot) sysroot="${2:?}"; shift 2 ;;
    --jobs) jobs="${2:?}"; shift 2 ;;
    --native-only) native_only=1; shift ;;
    --build-id) build_id="${2:?}"; shift 2 ;;
    -h|--help)
      printf '%s\n' 'Usage: build-cpython.sh --cache-root DIR --emsdk DIR --sysroot DIR [--jobs 1..4] [--native-only] [--build-id ID]'
      exit 0
      ;;
    *) printf 'unknown option: %s\n' "$1" >&2; exit 2 ;;
  esac
done
[[ "$build_id" =~ ^[a-zA-Z0-9][a-zA-Z0-9._-]*$ ]] || { echo 'build-id must be a simple identifier' >&2; exit 2; }
[[ -n "$cache_root" && -n "$emsdk" && -n "$sysroot" ]] || { echo 'cache-root, emsdk, and sysroot are required' >&2; exit 2; }
[[ "$jobs" =~ ^[1-4]$ ]] || { echo 'jobs must be between 1 and 4' >&2; exit 2; }
cache_root="$(blr_runtime_require_outside_checkout "$cache_root" cache-root "$REPO_ROOT")"
[[ "$emsdk" = /* && "$sysroot" = /* ]] || { echo 'emsdk and sysroot must be absolute' >&2; exit 2; }
emsdk="$(realpath -e -- "$emsdk")"
sysroot="$(blr_runtime_canonical_path "$sysroot")"
suffix=""
[[ "$build_id" = main ]] || suffix="-$build_id"
python_root="$(blr_runtime_canonical_path "$cache_root/python$suffix")"
blr_runtime_require_disjoint "$cache_root" cache-root "$emsdk" emsdk
[[ -f "$cache_root/.blr-runtime-cache-v1" ]] || { echo 'cache root must be initialized by dependency acquisition' >&2; exit 2; }
case "$sysroot/" in "$cache_root/"*) ;; *) echo 'sysroot must resolve inside the explicitly owned cache root' >&2; exit 2;; esac
[[ "$sysroot" != "$cache_root" ]] || { echo 'sysroot cannot be the cache root itself' >&2; exit 2; }
case "$python_root/" in "$cache_root/"*) ;; *) echo 'CPython build root must resolve inside the explicitly owned cache root' >&2; exit 2;; esac
blr_runtime_require_disjoint "$sysroot" sysroot "$python_root" cpython-build-root
if (( ! native_only )); then
  em_cache="${EM_CACHE:-}"
  [[ "$em_cache" = /* && -d "$em_cache" && -w "$em_cache" ]] || { echo 'EM_CACHE must name an existing writable absolute directory' >&2; exit 2; }
  em_cache="$(realpath -e -- "$em_cache")"
  blr_runtime_require_disjoint "$cache_root" cache-root "$em_cache" em-cache
  blr_runtime_require_disjoint "$emsdk" emsdk "$em_cache" em-cache
  [[ -f "$sysroot/lib/libexpat.a" ]] || { echo 'build pinned wasm Expat before CPython' >&2; exit 2; }
fi
[[ -f "$emsdk/emsdk_env.sh" ]] || { echo 'emsdk path is invalid' >&2; exit 2; }

download_dir="$python_root/downloads"
source_dir="$python_root/src/Python-3.13.13"
native_build="$python_root/build/python-native"
wasm_build="$python_root/build/python-wasm-system-expat"
archive="$download_dir/Python-3.13.13.tar.xz"
expected_sha=2ab91ff401783ccca64f75d10c882e957bdfd60e2bf5a72f8421793729b78a71
pins="$SCRIPT_DIR/pins.json"
host_cc="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["host_tools"]["gcc"]["path"])' "$pins")"
expected_cc_sha="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["host_tools"]["gcc"]["sha256"])' "$pins")"
expected_cc_version="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["host_tools"]["gcc"]["version"])' "$pins")"
resolved_cc="$(realpath -e -- "$host_cc")"
[[ "$(sha256sum "$resolved_cc" | cut -d ' ' -f1)" = "$expected_cc_sha" && "$("$resolved_cc" --version | head -n1)" = "$expected_cc_version" ]] || { echo 'pinned host gcc mismatch' >&2; exit 1; }
mkdir -p "$download_dir" "$python_root/src" "$python_root/build"
if [[ ! -f "$archive" ]]; then
  curl --fail --location --retry 3 --output "$archive.part" https://www.python.org/ftp/python/3.13.13/Python-3.13.13.tar.xz
  mv -- "$archive.part" "$archive"
fi
printf '%s  %s\n' "$expected_sha" "$archive" | sha256sum --check -
[[ ! -e "$source_dir" ]] || { echo "refusing to reuse extracted Python source: $source_dir" >&2; exit 2; }
tar -C "$python_root/src" -xf "$archive"
[[ ! -e "$native_build" && ! -e "$wasm_build" ]] || { echo 'refusing to overwrite existing CPython build directories' >&2; exit 2; }
mkdir -p "$native_build" "$wasm_build"

if (cd "$native_build" && CC="$resolved_cc" "$source_dir/configure" -C > "$python_root/native-configure.log" 2>&1); then
  :
else
  rc=$?
  tail -n 80 "$python_root/native-configure.log" >&2
  exit "$rc"
fi
if (cd "$native_build" && make -j"$jobs" > "$python_root/native-build.log" 2>&1); then
  :
else
  rc=$?
  tail -n 80 "$python_root/native-build.log" >&2
  exit "$rc"
fi
native_python="$native_build/python"
[[ -x "$native_python" ]] || { echo 'CPython native build-python missing' >&2; exit 1; }
[[ "$("$native_python" --version 2>&1)" = 'Python 3.13.13' ]] || { "$native_python" --version >&2; exit 1; }

python3 - "$native_python" "$archive" "$(realpath -e -- "${BASH_SOURCE[0]}")" "$resolved_cc" "$expected_cc_version" "$cache_root/python-native-receipt$suffix.json" <<'PY'
import hashlib
import json
import pathlib
import sys

binary, archive, script, compiler, compiler_version, receipt = sys.argv[1:]
binary, archive, script, compiler, receipt = map(pathlib.Path, (binary, archive, script, compiler, receipt))
def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()
if receipt.exists():
    raise SystemExit(f"refusing to overwrite Python receipt: {receipt}")
payload = {
    "schema": "blr-native-python-v1",
    "python": {"size": binary.stat().st_size, "sha256": sha(binary)},
    "python_version": "3.13.13",
    "inputs": {"cpython_archive_sha256": sha(archive), "build_script_sha256": sha(script)},
    "compiler": {"path": str(compiler), "version": compiler_version, "sha256": sha(compiler)},
}
with receipt.open("x", encoding="utf-8") as stream:
    json.dump(payload, stream, indent=2)
    stream.write("\n")
print(json.dumps(payload, sort_keys=True))
PY

if (( native_only )); then
  printf 'CPYTHON_NATIVE_OK version=3.13.13 python=%s\n' "$native_python"
  exit 0
fi

source "$SCRIPT_DIR/../activate-emsdk.sh"
blr_activate_emsdk "$emsdk" "$em_cache" >/dev/null
export CONFIG_SITE="$source_dir/Tools/wasm/config.site-wasm32-emscripten"
export CFLAGS='-fexceptions -DPY_CALL_TRAMPOLINE'
export LIBEXPAT_CFLAGS="-I$sysroot/include"
export LIBEXPAT_LDFLAGS="-L$sysroot/lib -lexpat"
if (cd "$wasm_build" && emconfigure "$source_dir/configure" -C \
  --host=wasm32-unknown-emscripten \
  --build=x86_64-pc-linux-gnu \
  --enable-wasm-pthreads \
  --with-build-python="$native_python" \
  --prefix="$sysroot" \
  --disable-shared \
  --disable-test-modules \
  --with-ensurepip=no \
  --with-system-expat > "$python_root/wasm-configure.log" 2>&1); then
  :
else
  rc=$?
  tail -n 100 "$python_root/wasm-configure.log" >&2
  exit "$rc"
fi
if (cd "$wasm_build" && emmake make -j"$jobs" > "$python_root/wasm-build.log" 2>&1); then
  :
else
  rc=$?
  tail -n 100 "$python_root/wasm-build.log" >&2
  exit "$rc"
fi
if (cd "$wasm_build" && emmake make install > "$python_root/wasm-install.log" 2>&1); then
  :
else
  rc=$?
  tail -n 80 "$python_root/wasm-install.log" >&2
  exit "$rc"
fi

fold_root="$python_root/archive-fold"
[[ ! -e "$fold_root" ]] || { echo "refusing to overwrite archive fold: $fold_root" >&2; exit 2; }
mkdir -p "$fold_root"
for object in "$wasm_build"/Modules/_decimal/libmpdec/*.o "$wasm_build"/Modules/_hacl/Hacl_Hash_SHA2.o; do
  [[ -f "$object" ]] || continue
  cp -- "$object" "$fold_root/pymod_$(basename "$object")"
done
shopt -s nullglob
objects=("$fold_root"/*.o)
(( ${#objects[@]} > 0 )) || { echo 'expected CPython support objects were not built' >&2; exit 1; }
emar r "$sysroot/lib/libpython3.13.a" "${objects[@]}"

[[ -f "$sysroot/include/python3.13/pyconfig.h" && -f "$sysroot/lib/libpython3.13.a" ]] || { echo 'CPython install is incomplete' >&2; exit 1; }
if ! rg -q '^#define SIZEOF_VOID_P 4$' "$sysroot/include/python3.13/pyconfig.h"; then
  echo 'CPython target is not 32-bit' >&2
  exit 1
fi
members="$python_root/python-archive-members.txt"
llvm-ar t "$sysroot/lib/libpython3.13.a" > "$members"
if rg -q '^(xmlparse|xmltok|xmlrole|pymod_xml)' "$members"; then
  echo 'system-Expat CPython archive contains bundled Expat objects' >&2
  exit 1
fi
printf 'CPYTHON_WASM_OK version=3.13.13 archive=%s\n' "$sysroot/lib/libpython3.13.a"
