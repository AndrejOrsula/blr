#!/usr/bin/env bash
set -euo pipefail

PYTHON_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SCRIPT_DIR="$(cd "$PYTHON_DIR/.." && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
activate_emsdk="$SCRIPT_DIR/activate-emsdk.sh"
path_remap_flags_script="$PYTHON_DIR/path-remap-flags.sh"
normalizer="$PYTHON_DIR/normalize_sysconfig.py"
for dependency in \
  "$SCRIPT_DIR/path_guard.sh" \
  "$activate_emsdk" \
  "$SCRIPT_DIR/pins.json" \
  "$path_remap_flags_script" \
  "$normalizer"; do
  [[ -f "$dependency" ]] || { printf 'missing CPython recipe dependency: %s\n' "$dependency" >&2; exit 1; }
done
source "$SCRIPT_DIR/path_guard.sh"
# shellcheck source=/dev/null
source "$activate_emsdk"
# shellcheck source=/dev/null
source "$path_remap_flags_script"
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
  # The install is overlaid onto the dependency sysroot, so files an earlier CPython install left
  # there would survive the overlay and change the pinned sysroot tree.
  [[ ! -e "$sysroot/lib/python3.13" && ! -e "$sysroot/lib/libpython3.13.a" ]] || { echo 'sysroot already contains a CPython install; build CPython into a new dependency sysroot' >&2; exit 2; }
fi
[[ -f "$emsdk/emsdk_env.sh" ]] || { echo 'emsdk path is invalid' >&2; exit 2; }

pins="$SCRIPT_DIR/pins.json"
cpython_version="$(python3 -c 'import json,re,sys; v=json.load(open(sys.argv[1]))["cpython"]["version"]; assert re.fullmatch(r"3[.]13[.][0-9]+", v), v; print(v)' "$pins")" || { echo 'pins.json cpython.version must be a 3.13 patch release' >&2; exit 1; }
archive_url="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["cpython"]["archive_url"])' "$pins")"
expected_sha="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["cpython"]["archive_sha256"])' "$pins")"
[[ "$archive_url" = "https://www.python.org/ftp/python/$cpython_version/Python-$cpython_version.tar.xz" ]] || { echo 'pins.json cpython.archive_url does not name the pinned version' >&2; exit 1; }
download_dir="$python_root/downloads"
source_dir="$python_root/src/Python-$cpython_version"
native_build="$python_root/build/python-native"
wasm_build="$python_root/build/python-wasm-system-expat"
wasm_stage="$python_root/stage/python-wasm-system-expat"
archive="$download_dir/Python-$cpython_version.tar.xz"
host_cc="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["host_tools"]["gcc"]["path"])' "$pins")"
expected_cc_sha="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["host_tools"]["gcc"]["sha256"])' "$pins")"
expected_cc_version="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["host_tools"]["gcc"]["version"])' "$pins")"
# Modules/getbuildinfo.c embeds __DATE__ and __TIME__ in libpython3.13.a. Clang derives both from
# SOURCE_DATE_EPOCH, which is pinned to the newest member mtime of the pinned source archive.
source_date_epoch="$(python3 -c 'import json,sys; v=json.load(open(sys.argv[1]))["cpython"]["source_date_epoch"]; assert type(v) is int and v > 0; print(v)' "$pins")" || { echo 'pins.json cpython.source_date_epoch must be a positive integer' >&2; exit 1; }
resolved_cc="$(realpath -e -- "$host_cc")"
[[ "$(sha256sum "$resolved_cc" | cut -d ' ' -f1)" = "$expected_cc_sha" && "$("$resolved_cc" --version | head -n1)" = "$expected_cc_version" ]] || { echo 'pinned host gcc mismatch' >&2; exit 1; }
mkdir -p "$download_dir" "$python_root/src" "$python_root/build"
if [[ ! -f "$archive" ]]; then
  curl --fail --location --retry 3 --output "$archive.part" "$archive_url"
  mv -- "$archive.part" "$archive"
fi
printf '%s  %s\n' "$expected_sha" "$archive" | sha256sum --check -
[[ ! -e "$source_dir" ]] || { echo "refusing to reuse extracted Python source: $source_dir" >&2; exit 2; }
tar -C "$python_root/src" -xf "$archive"
python3 - "$source_dir/Makefile.pre.in" <<'PY'
# CPYTHON_GETPATH_PATCH_BEGIN
import os
import pathlib
import sys

path = pathlib.Path(sys.argv[1])
original = path.read_bytes()
vpath_declaration = b"VPATH=\t\t@srcdir@\n"
getpath_macro = b"\t\t-DVPATH='\"$(VPATH)\"' \\\n"
if original.count(vpath_declaration) != 1:
    raise SystemExit("expected one exact VPATH declaration in pinned Makefile.pre.in")
if original.count(getpath_macro) != 1:
    raise SystemExit("expected one exact getpath.c VPATH macro recipe in pinned Makefile.pre.in")
if b"PYTHON_GETPATH_VPATH" in original:
    raise SystemExit("Makefile.pre.in already contains the getpath VPATH override")

updated = original.replace(
    vpath_declaration,
    vpath_declaration + b"PYTHON_GETPATH_VPATH= $(VPATH)\n",
    1,
).replace(
    getpath_macro,
    b"\t\t-DVPATH='\"$(PYTHON_GETPATH_VPATH)\"' \\\n",
    1,
)
if updated == original:
    raise SystemExit("no Makefile.pre.in changes were produced")

mode = path.stat().st_mode & 0o777
temporary = path.with_name(f".{path.name}.getpath-vpath-{os.getpid()}.tmp")
if temporary.exists():
    raise SystemExit(f"refusing to overwrite temporary file: {temporary}")
try:
    temporary.write_bytes(updated)
    temporary.chmod(mode)
    temporary.replace(path)
finally:
    if temporary.exists():
        temporary.unlink()
print("CPYTHON_GETPATH_VPATH_PATCHED declarations=1 recipe=1 native-default=preserved")
# CPYTHON_GETPATH_PATCH_END
PY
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
[[ "$("$native_python" --version 2>&1)" = "Python $cpython_version" ]] || { "$native_python" --version >&2; exit 1; }

python3 - "$native_python" "$archive" "$(realpath -e -- "${BASH_SOURCE[0]}")" "$resolved_cc" "$expected_cc_version" "$cache_root/python-native-receipt$suffix.json" "$cpython_version" <<'PY'
import hashlib
import json
import pathlib
import sys

binary, archive, script, compiler, compiler_version, receipt, version = sys.argv[1:]
binary, archive, script, compiler, receipt = map(pathlib.Path, (binary, archive, script, compiler, receipt))
def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()
if receipt.exists():
    raise SystemExit(f"refusing to overwrite Python receipt: {receipt}")
payload = {
    "schema": "blr-native-python-v1",
    "python": {"size": binary.stat().st_size, "sha256": sha(binary)},
    "python_version": version,
    "inputs": {"cpython_archive_sha256": sha(archive), "build_script_sha256": sha(script)},
    "compiler": {"path": str(compiler), "version": compiler_version, "sha256": sha(compiler)},
}
with receipt.open("x", encoding="utf-8") as stream:
    json.dump(payload, stream, indent=2)
    stream.write("\n")
print(json.dumps(payload, sort_keys=True))
PY

if (( native_only )); then
  printf 'CPYTHON_NATIVE_OK version=%s python=%s\n' "$cpython_version" "$native_python"
  exit 0
fi

blr_activate_emsdk "$emsdk" "$em_cache" >/dev/null
export CONFIG_SITE="$source_dir/Tools/wasm/config.site-wasm32-emscripten"
# Clang applies the last matching map, so parents precede the roots nested inside
# them: source and build paths then receive stable names that do not include the
# private cache location or the build id.
path_remap_flags="$(blr_cpython_path_remap_flags \
  "$cache_root" /build/cache \
  "$python_root" /build/cpython \
  "$sysroot" /assets \
  "$native_build" /build/cpython-native \
  "$wasm_build" /build/cpython-wasm \
  "$source_dir" /build/cpython-src \
  "$emsdk" /toolchain/emsdk \
  "$em_cache" /toolchain/em-cache)"
export CFLAGS="-fexceptions -DPY_CALL_TRAMPOLINE $path_remap_flags"
export LIBEXPAT_CFLAGS="-I$sysroot/include"
export LIBEXPAT_LDFLAGS="-L$sysroot/lib -lexpat"
if (cd "$wasm_build" && emconfigure "$source_dir/configure" -C \
  --host=wasm32-unknown-emscripten \
  --build=x86_64-pc-linux-gnu \
  --enable-wasm-pthreads \
  --with-build-python="$native_python" \
  --prefix=/assets \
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
if (cd "$wasm_build" && SOURCE_DATE_EPOCH="$source_date_epoch" emmake make -j"$jobs" PYTHON_GETPATH_VPATH=/build/cpython-src > "$python_root/wasm-build.log" 2>&1); then
  :
else
  rc=$?
  tail -n 100 "$python_root/wasm-build.log" >&2
  exit "$rc"
fi
[[ ! -e "$wasm_stage" ]] || { echo "refusing to reuse CPython install stage: $wasm_stage" >&2; exit 2; }
mkdir -p "$wasm_stage"
if (cd "$wasm_build" && DESTDIR="$wasm_stage" emmake make install PYTHON_GETPATH_VPATH=/build/cpython-src > "$python_root/wasm-install.log" 2>&1); then
  :
else
  rc=$?
  tail -n 80 "$python_root/wasm-install.log" >&2
  exit "$rc"
fi

stage_assets="$wasm_stage/assets"
[[ -d "$stage_assets/include" && -d "$stage_assets/lib" ]] || { echo 'staged CPython install must contain assets/include and assets/lib' >&2; exit 1; }
sysconfig_files=("$stage_assets"/lib/python3.13/_sysconfigdata_*.py)
(( ${#sysconfig_files[@]} == 1 )) || { echo 'expected exactly one generated CPython _sysconfigdata module' >&2; exit 1; }
normalization_maps=(
  "$source_dir=/build/cpython-src"
  "$wasm_build=/build/cpython-wasm"
  "$native_build=/build/cpython-native"
  "$sysroot=/assets"
  "$em_cache=/toolchain/em-cache"
  "$emsdk=/toolchain/emsdk"
  "$python_root=/build/cpython"
  "$cache_root=/build/cache"
)
normalization_args=()
for mapping in "${normalization_maps[@]}"; do
  normalization_args+=(--map "$mapping")
done
normalization_args+=(
  --expect-root "$source_dir"
  --expect-root "$wasm_build"
  --expect-root "$native_build"
  --expect-root "$sysroot"
  --expect-root "$em_cache"
  --expect-root "$emsdk"
)
python3 "$normalizer" "${sysconfig_files[0]}" "${normalization_args[@]}"
# Build-only metadata keeps the configured physical paths; it is normalized like _sysconfigdata.
normalization_text=(
  --text "$stage_assets/bin/python3.13-config"
  --text "$stage_assets/lib/python3.13/config-3.13-wasm32-emscripten/Makefile"
  --text "$stage_assets/lib/python3.13/config-3.13-wasm32-emscripten/config.c"
)
python3 "$normalizer" "${normalization_text[@]}" "${normalization_maps[@]/#/--map=}"
# Bytecode caches embed marshal and source-time details, and python3.13.js embeds the size of a
# stdlib zip that is not installed; neither is a runtime input, and both vary between builds.
find "$stage_assets" -depth -type d -name __pycache__ -exec rm -r -- {} +
rm -f -- "$stage_assets/bin/python3.13.js" "$stage_assets/bin/python3.js"
scan_status=0
leaked="$(grep -rlF -e "$cache_root" -e "$emsdk" -e "$em_cache" -- "$stage_assets")" || scan_status=$?
case "$scan_status" in
  0) printf 'CPython install retains private build paths:\n%s\n' "$leaked" >&2; exit 1 ;;
  1) ;;
  *) echo 'private build path scan of the CPython install failed' >&2; exit 1 ;;
esac

# CPython's logical prefix remains /assets; DESTDIR is only the owned staging
# root. Overlay the staged assets so the sysroot retains its include/lib layout.
cp -a -- "$stage_assets/." "$sysroot/"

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
if ! grep -Eq '^#define SIZEOF_VOID_P 4$' "$sysroot/include/python3.13/pyconfig.h"; then
  echo 'CPython target is not 32-bit' >&2
  exit 1
fi
members="$python_root/python-archive-members.txt"
"$emsdk/upstream/bin/llvm-ar" t "$sysroot/lib/libpython3.13.a" > "$members"
if grep -Eq '^(xmlparse|xmltok|xmlrole|pymod_xml)' "$members"; then
  echo 'system-Expat CPython archive contains bundled Expat objects' >&2
  exit 1
fi
printf 'CPYTHON_WASM_OK version=%s archive=%s\n' "$cpython_version" "$sysroot/lib/libpython3.13.a"
